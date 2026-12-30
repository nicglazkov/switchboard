//! Settings > Devices: the computers and phones paired with the home computer, each with its own key
//! (docs/plans/2026-11-22-keys-phase-1-2.md, task 2.10). Add a device shows a code, the same thing as a link and as
//! a QR code, and counts down until it runs out; the card turns to "paired" the moment a device joins with it.
//! Remove says what it does before it does it. Under the list, the card for moving to keys: what is left before
//! the home computer can stop answering on the network.
//!
//! The page is in the sidebar when the server connects devices with keys, and on the home computer while keys are
//! off, where it is one card that turns them on (settings.rs `in_sidebar`). On the home computer it also says
//! which relay is in use, and changes it. What it says and in what order is worked out in sb_core::keys, which has
//! the tests; this file lays it out.

use std::time::Duration;

use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, IntoElement, ParentElement, SharedString, StatefulInteractiveElement,
    Styled, div, prelude::*, px, relative,
};
use sb_core::keys::{self, Device, DeviceRow, HeldDevice, HeldList, ModeRefusal, Moving, OfferView, PairOffer};

use super::SettingsView;
use crate::state::AppState;
use crate::theme::{NUM, Theme};
use crate::ui;

/// While a code shows, the countdown moves every second and the list is read again every other one, so the card
/// turns to "paired" within a couple of seconds of the device joining.
const TICK: Duration = Duration::from_secs(1);
const LIST_EVERY: u32 = 2;
/// While the page is open and no code shows, the list is read again this often, so "Not connected yet" becomes
/// "Connected" without the page being left and opened again.
const PAGE_EVERY: Duration = Duration::from_secs(10);
/// A Copy button says "Copied" for this long (seconds).
const COPIED_FOR: f64 = 1.6;
/// The QR tile's side, in points.
const QR_SIDE: f32 = 176.;
/// How long the page waits for a server that is restarting with a new setting, in ticks.
const RESTART_TICKS: u32 = 60;

fn paired_computer(devices: &[Device], id: &str, machine: &str) -> bool {
    !machine.is_empty()
        && devices.iter().any(|d| d.id == id && d.kind == "computer" && d.machine.as_deref() == Some(machine))
}

#[derive(Default)]
pub(super) struct Pane {
    editing: Option<String>,
    /// The server address the shown paired-device list came from.
    listed_base: Option<String>,
    devices: Option<Result<Vec<Device>, String>>,
    /// What the home computer says about the list as a whole.
    notes: keys::ListNotes,
    loading: bool,
    /// Add a device: the code showing.
    add: Option<Add>,
    /// The new computer whose folder question waits for that card to go.
    folder_wait: FolderWait,
    /// Screenshots: the Remove confirm that SB_SHOT_DEVICES=remove asks for has been opened.
    #[cfg_attr(not(feature = "shots"), allow(dead_code))]
    shot_removed: bool,
    /// A code was asked for and has not come yet, and why the last ask failed.
    asking: bool,
    add_err: Option<String>,
    /// The device whose Remove was clicked: its row is open, saying what removal does.
    confirm: Option<String>,
    /// The device being removed, and why the last removal failed.
    removing: Option<String>,
    error: Option<String>,
    /// Which Copy button was last pressed, and when.
    copied: Option<(Copied, f64)>,
    /// Close the network port asks twice.
    close_armed: Option<f64>,
    closing: bool,
    close_err: Option<String>,
    /// Bumped when the page closes or a new code is asked for, so an older countdown stops.
    watch: u64,
    /// Bumped when the page opens or closes, so an older look at the list stops.
    page_watch: u64,
    /// How many looks at the list failed in a row.
    misses: u32,
    /// Pair this computer: going, and why the last try failed.
    pairing: bool,
    pair_err: Option<String>,
    /// The last try said this computer is paired with another home computer: the button says Replace, and the
    /// next press says so to the node.
    pair_replace: bool,
    /// Turn keys on: going, what the server said instead of doing it, and any other failure.
    turning: bool,
    turn_no: Option<ModeRefusal>,
    turn_err: Option<String>,
    /// What the server said instead of closing the port.
    close_no: Option<ModeRefusal>,
    /// The server took a new setting and is restarting: the page waits for it. `restart_late` once it has waited
    /// long enough to say so.
    restarting: bool,
    restart_late: bool,
    mode_watch: u64,
    /// The relay: its field is open, a change is being sent, and why the last one failed.
    relay_open: bool,
    relay_busy: bool,
    relay_err: Option<String>,
    /// On a computer that joined a home: the home computer's list of devices as this computer holds it, the
    /// device whose Block or Unblock is being sent, and why the last one failed.
    held: Option<HeldList>,
    blocking: Option<String>,
    block_err: Option<String>,
    /// Settling a rival home claim ("This one stays home", #572).
    staying: bool,
    stay_confirm: Option<String>,
    stay_err: Option<String>,
}

/// A computer that has just paired shows up as a new machine, and Settings would open its page to ask for its
/// Claude folder (state.rs `ask_roots`). While Add a device is showing (the code, then "is paired") that would pull
/// the user off the card, so the question waits here until the card goes.
#[derive(Default, Debug)]
pub(super) struct FolderWait(Option<String>);

impl Pane {
    fn take_base(&mut self, base: String) {
        if self.listed_base.as_deref() != Some(base.as_str()) {
            self.editing = None;
            self.confirm = None;
            self.removing = None;
            self.stay_confirm = None;
            self.stay_err = None;
        }
        self.listed_base = Some(base);
    }

    fn listed_at(&self, current: Option<&str>) -> Option<String> {
        let base = self.listed_base.as_deref()?;
        (current == Some(base)).then(|| base.to_string())
    }

    fn finish_stay(&mut self, pair: &str, result: Result<(), String>) {
        self.staying = false;
        // A poll may already have brought in another claim.
        if self.notes.claim_pair.as_deref() != Some(pair) {
            return;
        }
        match result {
            Ok(()) => {
                self.notes.claimed = None;
                self.notes.claim_pair = None;
            }
            Err(e) => self.stay_err = Some(format!("Couldn't settle it. {e} Try again.")),
        }
    }

    fn confirm_home(&mut self) -> Option<String> {
        let pair = self.notes.claim_pair.clone()?;
        if self.stay_confirm.take().as_ref() == Some(&pair) {
            Some(pair)
        } else {
            self.stay_confirm = Some(pair);
            None
        }
    }
}

impl FolderWait {
    /// A machine's folder question is due. True when it waits (`on_devices`: the Devices page is showing;
    /// `adding`: its Add a device card is up).
    pub(super) fn hold(&mut self, on_devices: bool, adding: bool, machine: &str) -> bool {
        let wait = on_devices && adding;
        if wait {
            self.0 = Some(machine.to_string());
        }
        wait
    }

    /// The card has gone: the machine whose question waited, once.
    pub(super) fn release(&mut self) -> Option<String> {
        self.0.take()
    }

    /// The page was left: nothing is opened later. The question was not marked as asked, so it comes again.
    pub(super) fn forget(&mut self) {
        self.0 = None;
    }
}

/// True the first time it is asked with this flag, and never again: for what a screenshot hook does once.
#[cfg_attr(not(feature = "shots"), allow(dead_code))]
fn first_time(done: &mut bool) -> bool {
    !std::mem::replace(done, true)
}

struct Add {
    offer: PairOffer,
    qr: Option<crate::qr::Qr>,
    /// Device IDs seen before the code was made.
    known: Option<Vec<String>>,
    paired: Option<String>,
    computer: Option<String>,
}

impl Add {
    // A network change must not mint another secret or extend this offer.
    fn refresh_addresses(&mut self, node: &keys::NodeStatus) {
        let Some(id) = node.id.as_ref() else { return };
        let Some((base, label)) = self.offer.link.rsplit_once("&n=") else { return };
        if node.role != keys::Role::Home
            || !(label.starts_with("Home%20at%20") || label == "Home%20%28no%20address%29")
            || !base.starts_with(&format!("switchboard://pair/1?h={id}&"))
        {
            return;
        }
        let current = keys::invitation_label(node.addrs.iter().filter_map(|a| a.parse().ok()))
            .replace(' ', "%20")
            .replace(':', "%3A")
            .replace(',', "%2C")
            .replace('(', "%28")
            .replace(')', "%29");
        if current != label {
            self.offer.link = format!("{base}&n={current}");
            self.qr = crate::qr::Qr::of(&self.offer.link);
        }
    }

    fn waiting(&self, now: f64) -> bool {
        self.paired.is_none() && keys::offer_left(&self.offer, now) > 0.
    }

    fn joined<'a>(&self, list: &'a [Device]) -> Option<&'a Device> {
        let known = self.known.as_deref()?;
        let mut matches = list.iter().filter(|d| !known.contains(&d.id) && d.paired <= self.offer.expires);
        let first = matches.next()?;
        matches.next().is_none().then_some(first)
    }

    fn observe(&mut self, list: &[Device]) -> bool {
        if let Some(d) = self.joined(list) {
            if self.paired.is_some() {
                return false;
            }
            self.paired = Some(d.name.clone());
            if d.kind == "computer" {
                self.computer = d.machine.clone().filter(|m| !m.is_empty());
            }
            return true;
        }
        if let Some(known) = &self.known
            && list.iter().any(|d| !known.contains(&d.id) && d.paired <= self.offer.expires)
        {
            let changed = self.paired.is_none() || self.computer.is_some();
            self.paired = Some("More than one device".into());
            self.computer = None;
            return changed;
        }
        false
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Copied {
    Code,
    Link,
    /// The command a server that cannot restart itself asks for.
    Command,
    /// This home computer's address, for a link without a relay.
    Address,
}

/// A Copy button's label: "Copied" for a moment after it was pressed.
fn copy_label(copied: Option<(Copied, f64)>, which: Copied, now: f64) -> &'static str {
    match (copied, which) {
        (Some((c, at)), _) if c == which && (0.0..COPIED_FOR).contains(&(now - at)) => "Copied",
        (_, Copied::Code) => "Copy code",
        (_, Copied::Link) => "Copy link",
        (_, Copied::Command) => "Copy",
        (_, Copied::Address) => "Copy address",
    }
}

/// A code's two halves as they are drawn, "ABCD" and "EFGH".
fn code_halves(code: &str) -> (String, String) {
    let shown = keys::group_code(code);
    match shown.split_once('-') {
        Some((a, b)) => (a.to_string(), b.to_string()),
        None => (shown, String::new()),
    }
}

impl SettingsView {
    pub(super) fn devices_open(&mut self, cx: &mut Context<Self>) {
        self.dev.error = None;
        self.devices_load(cx);
        self.app.update(cx, |s, cx| s.load_keys(cx));
        self.devices_keep_fresh(cx);
        // Screenshots: SB_SHOT_DEVICES=add opens with a code showing.
        #[cfg(feature = "shots")]
        if std::env::var("SB_SHOT_DEVICES").is_ok_and(|v| v == "add") {
            self.devices_add(cx);
        }
        // SB_SHOT_DEVICES=relay opens the relay's field; =byhand shows a server that cannot restart itself.
        #[cfg(feature = "shots")]
        match std::env::var("SB_SHOT_DEVICES").as_deref() {
            Ok("relay") => self.dev.relay_open = true,
            Ok("byhand") => {
                self.dev.turn_no = Some(ModeRefusal {
                    text: "Nothing was changed. This server was started by hand from a copy of the code, so it can't \
                           restart itself. To turn keys on, run this on the home computer, then start the server \
                           again:"
                        .into(),
                    command: Some("python3 /srv/switchboard/server/keys.py on".into()),
                    blockers: vec![],
                })
            }
            Ok("restarting") => self.dev.restarting = true,
            _ => {}
        }
    }

    /// The list and the report, read again every few seconds for as long as this page is open.
    fn devices_keep_fresh(&mut self, cx: &mut Context<Self>) {
        self.dev.page_watch += 1;
        let ticket = self.dev.page_watch;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(PAGE_EVERY).await;
                let go_on = this.update(cx, |v, cx| {
                    if v.dev.page_watch != ticket {
                        return false;
                    }
                    // While a code waits, the countdown reads the list itself, and more often.
                    let waiting = v.dev.add.as_ref().is_some_and(|a| a.waiting(AppState::now()));
                    if !waiting && v.dev.confirm.is_none() {
                        v.devices_load(cx);
                        v.app.update(cx, |s, cx| s.load_keys(cx));
                    }
                    true
                });
                if !go_on.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
    }

    /// A new machine's folder question is due (settings.rs `ask_root`). True when it waits for the Add a device
    /// card to go, so the user stays on "is paired".
    pub(super) fn devices_hold_folder(&mut self, machine: &str) -> bool {
        let adding = self.dev.add.is_some();
        self.dev.folder_wait.hold(self.section == super::Section::Devices, adding, machine)
    }

    pub(super) fn devices_close(&mut self) {
        self.dev.stay_confirm = None;
        self.dev.watch += 1;
        self.dev.asking = false;
        self.dev.page_watch += 1;
        self.dev.add = None;
        self.dev.folder_wait.forget();
        self.dev.confirm = None;
        self.dev.close_armed = None;
        self.dev.add_err = None;
        self.dev.relay_open = false;
        self.dev.relay_err = None;
        self.dev.turn_no = None;
        self.dev.turn_err = None;
        self.dev.close_no = None;
    }

    /// The list this computer holds, from its own node: asked whenever the page looks at the server's list, and
    /// answered with the home computer away too.
    fn devices_load_held(&mut self, cx: &mut Context<Self>) {
        let app = self.app.read(cx);
        if !app.keys.joined() {
            self.dev.held = None;
            return;
        }
        let node = app.node.clone();
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { node.held() }).await;
            let _ = this.update(cx, |v, cx| {
                // (a look that failed keeps what shows: the node is restarting, or busy)
                if let Ok(list) = res
                    && v.dev.held.as_ref() != Some(&list)
                {
                    v.dev.held = Some(list);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Block or Unblock on a row of that list.
    fn devices_block(&mut self, id: String, block: bool, cx: &mut Context<Self>) {
        if self.dev.blocking.is_some() {
            return;
        }
        self.dev.blocking = Some(id.clone());
        self.dev.block_err = None;
        cx.notify();
        let node = self.app.read(cx).node.clone();
        cx.spawn(async move |this, cx| {
            let id2 = id.clone();
            let res = cx.background_executor().spawn(async move { node.block(&id2, block) }).await;
            let _ = this.update(cx, |v, cx| {
                v.dev.blocking = None;
                match res {
                    Ok(()) => {
                        if let Some(d) = v.dev.held.as_mut().and_then(|h| h.devices.iter_mut().find(|d| d.id == id)) {
                            d.blocked = block;
                        }
                        v.devices_load_held(cx);
                    }
                    Err(e) => {
                        let what = if block { "Couldn't block this device." } else { "Couldn't unblock this device." };
                        v.dev.block_err = Some(format!("{what} {e} Try again."));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn devices_load(&mut self, cx: &mut Context<Self>) {
        self.devices_load_held(cx);
        if self.dev.loading {
            return;
        }
        self.dev.loading = true;
        let core = self.app.read(cx).core.clone();
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { core.keys_devices_and_notes_with_base() }).await;
            let _ = this.update(cx, |v, cx| {
                v.dev.loading = false;
                let res = res.map(|(list, notes, base)| {
                    v.dev.take_base(base);
                    if v.dev.notes.claim_pair != notes.claim_pair {
                        v.dev.stay_confirm = None;
                        v.dev.stay_err = None;
                    }
                    v.dev.notes = notes;
                    list
                });
                v.devices_took(res.map_err(|e| e.to_string()), cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// A fresh list: shown, and looked through for the device that joined with the code on screen.
    fn devices_took(&mut self, res: Result<Vec<Device>, String>, cx: &mut Context<Self>) {
        if let (Ok(list), Some(add)) = (&res, self.dev.add.as_mut())
            && add.observe(list)
        {
            // The report under the list counts this device from now on.
            self.app.update(cx, |s, cx| s.load_keys(cx));
        }
        // A list that could not be read while a good one shows (one missed look while a code counts down, or one
        // of the page's own looks) is not worth replacing the page with. A second miss in a row is.
        self.dev.misses = if res.is_ok() { 0 } else { self.dev.misses + 1 };
        if res.is_ok() || !matches!(self.dev.devices, Some(Ok(_))) || (self.dev.add.is_none() && self.dev.misses > 1) {
            self.dev.devices = Some(res);
        }
        // Screenshots: SB_SHOT_DEVICES=remove opens the first other device's Remove, on the first list that comes.
        // Once: the list is looked at again every few seconds, and a confirm that was cancelled stays closed.
        #[cfg(feature = "shots")]
        if std::env::var("SB_SHOT_DEVICES").is_ok_and(|v| v == "remove")
            && let Some(Ok(list)) = &self.dev.devices
            && first_time(&mut self.dev.shot_removed)
        {
            let app = self.app.read(cx);
            let rows = keys::device_rows(list, AppState::now(), app.keys.node.as_ref());
            self.dev.confirm = rows.iter().find(|r| !r.here).map(|r| r.id.clone());
        }
    }

    /// Add a device: asks the home computer for a code, and watches for the device that joins with it.
    fn devices_add(&mut self, cx: &mut Context<Self>) {
        if self.dev.asking {
            return;
        }
        self.dev.asking = true;
        self.dev.add_err = None;
        self.dev.add = None;
        self.dev.watch += 1;
        let ticket = self.dev.watch;
        cx.notify();
        let core = self.app.read(cx).core.clone();
        cx.spawn(async move |this, cx| {
            let (known, offer) = cx
                .background_executor()
                .spawn(async move {
                    // Take a snapshot before making the code.
                    let known = core.keys_devices();
                    (known, core.pair_device())
                })
                .await;
            let _ = this.update(cx, |v, cx| {
                if ticket != v.dev.watch {
                    return;
                }
                v.dev.asking = false;
                match offer {
                    Ok(offer) => {
                        let known = known.ok().map(|l| l.iter().map(|d| d.id.clone()).collect());
                        let qr = crate::qr::Qr::of(&offer.link);
                        v.dev.add = Some(Add { offer, qr, known, paired: None, computer: None });
                        v.dev.copied = None;
                        // To the very top, page heading included (scroll_to_item stops at the first child).
                        v.scroll.set_offset(gpui::point(px(0.), px(0.)));
                        v.devices_watch(cx);
                    }
                    Err(e) => v.dev.add_err = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Once a second while a code shows: the countdown moves, and every other second the list is read again.
    fn devices_watch(&mut self, cx: &mut Context<Self>) {
        self.dev.watch += 1;
        let ticket = self.dev.watch;
        cx.spawn(async move |this, cx| {
            let mut n = 0u32;
            loop {
                cx.background_executor().timer(TICK).await;
                n += 1;
                let go_on = this.update(cx, |v, cx| {
                    if v.dev.watch != ticket {
                        return false;
                    }
                    let Some(add) = &v.dev.add else { return false };
                    let view = keys::offer_view(&add.offer, add.paired.as_deref(), AppState::now());
                    cx.notify();
                    match view {
                        OfferView::Waiting(_) => {
                            if n.is_multiple_of(LIST_EVERY) {
                                if let (Some(add), Some(node)) = (&mut v.dev.add, &v.app.read(cx).keys.node) {
                                    add.refresh_addresses(node);
                                }
                                v.app.update(cx, |s, cx| s.load_keys(cx));
                                v.devices_load(cx);
                            }
                            true
                        }
                        // One last look: a device that joined in the code's final second still shows as paired.
                        OfferView::Expired => {
                            v.devices_load(cx);
                            false
                        }
                        OfferView::Paired(_) => false,
                    }
                });
                if !go_on.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
    }

    fn devices_copy(&mut self, which: Copied, cx: &mut Context<Self>) {
        let Some(add) = &self.dev.add else { return };
        let text = match which {
            Copied::Code => keys::group_code(&add.offer.code),
            _ => add.offer.link.clone(),
        };
        self.devices_copy_text(which, text, cx);
    }

    fn devices_copy_text(&mut self, which: Copied, text: String, cx: &mut Context<Self>) {
        crate::state::copy_text(cx, text);
        self.dev.copied = Some((which, AppState::now()));
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs_f64(COPIED_FOR + 0.05)).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    fn devices_remove(&mut self, id: String, here: bool, cx: &mut Context<Self>) {
        if self.dev.removing.is_some() || self.dev.confirm.as_ref() != Some(&id) {
            return;
        }
        let core = self.app.read(cx).core.clone();
        let Some(base) = self.dev.listed_at(core.server().as_deref()) else {
            self.dev.confirm = None;
            self.devices_load(cx);
            return;
        };
        self.dev.removing = Some(id.clone());
        self.dev.error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (id2, target) = (id.clone(), base.clone());
            let res = cx.background_executor().spawn(async move { core.remove_device_at(&target, &id2) }).await;
            let _ = this.update(cx, |v, cx| {
                if v.dev.listed_base.as_ref() != Some(&base) || v.dev.removing.as_ref() != Some(&id) {
                    return;
                }
                v.dev.removing = None;
                match res {
                    Ok(()) => {
                        v.dev.confirm = None;
                        if let Some(Ok(list)) = v.dev.devices.as_mut() {
                            list.retain(|d| d.id != id);
                        }
                        v.devices_load(cx);
                        v.app.update(cx, |s, cx| {
                            s.load_keys(cx);
                            // This computer's own key is gone: the board finds out now, not at the next poll.
                            if here {
                                s.refresh(cx);
                            }
                        });
                    }
                    Err(e) => v.dev.error = Some(format!("Couldn't remove this device. {e} Try again.")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn devices_home_stay(&mut self, cx: &mut Context<Self>) {
        if self.dev.staying {
            return;
        }
        let Some(pair) = self.dev.confirm_home() else {
            cx.notify();
            return;
        };
        self.dev.staying = true;
        self.dev.stay_err = None;
        cx.notify();
        let core = self.app.read(cx).core.clone();
        cx.spawn(async move |this, cx| {
            let (pair, res) = cx
                .background_executor()
                .spawn(async move {
                    let res = core.keys_home_stay(&pair);
                    (pair, res)
                })
                .await;
            let _ = this.update(cx, |v, cx| {
                v.dev.finish_stay(&pair, res.map_err(|e| e.to_string()));
                v.devices_load(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Close the network port: the first click arms it, the second sends it. Reached only when the server has a
    /// route for the switch (sb_core::keys::CLOSE_PORT_ROUTE); without one there is no button to click.
    fn devices_close_port(&mut self, cx: &mut Context<Self>) {
        if keys::CLOSE_PORT_ROUTE.is_none() || self.dev.closing {
            return;
        }
        let now = AppState::now();
        match super::arm_click(self.dev.close_armed, now) {
            super::ArmClick::Go => {}
            super::ArmClick::Wait => return,
            super::ArmClick::Arm => {
                self.dev.close_armed = Some(now);
                self.disarm_later(cx);
                cx.notify();
                return;
            }
        }
        self.dev.close_armed = None;
        self.dev.closing = true;
        self.dev.close_err = None;
        self.dev.close_no = None;
        cx.notify();
        let core = self.app.read(cx).core.clone();
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { core.keys_set_mode("only") }).await;
            let _ = this.update(cx, |v, cx| {
                v.dev.closing = false;
                match res {
                    Ok(Ok(restarting)) => v.devices_mode_taken(restarting, cx),
                    Ok(Err(no)) => v.dev.close_no = Some(no),
                    Err(e) => {
                        v.dev.close_err = Some(format!(
                            "Couldn't close the network port. {e} Check the listed devices and try again."
                        ))
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Turn keys on: asks the server on this home computer to connect devices with keys as well as by address.
    fn devices_turn_on(&mut self, cx: &mut Context<Self>) {
        if self.dev.turning || self.dev.restarting {
            return;
        }
        self.dev.turning = true;
        self.dev.turn_no = None;
        self.dev.turn_err = None;
        cx.notify();
        let core = self.app.read(cx).core.clone();
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { core.keys_set_mode("both") }).await;
            let _ = this.update(cx, |v, cx| {
                v.dev.turning = false;
                match res {
                    Ok(Ok(restarting)) => v.devices_mode_taken(restarting, cx),
                    Ok(Err(no)) => v.dev.turn_no = Some(no),
                    Err(e) => v.dev.turn_err = Some(format!("Couldn't turn on device keys. {e} Try again.")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The server took a new setting. When it restarts for it, the page asks once a second until the server says
    /// it runs with the new setting, then reads the list again.
    fn devices_mode_taken(&mut self, restarting: bool, cx: &mut Context<Self>) {
        self.dev.mode_watch += 1;
        self.dev.restart_late = false;
        if !restarting {
            self.app.update(cx, |s, cx| s.load_keys(cx));
            self.devices_load(cx);
            return;
        }
        self.dev.restarting = true;
        let ticket = self.dev.mode_watch;
        let was = self.app.read(cx).keys.server.as_ref().map(|r| r.keys);
        cx.spawn(async move |this, cx| {
            for _ in 0..RESTART_TICKS {
                cx.background_executor().timer(TICK).await;
                let go_on = this.update(cx, |v, cx| {
                    if v.dev.mode_watch != ticket {
                        return false;
                    }
                    if v.app.read(cx).keys.server.as_ref().map(|r| r.keys) != was {
                        v.dev.restarting = false;
                        v.dev.devices = None;
                        v.devices_load(cx);
                        cx.notify();
                        return false;
                    }
                    v.app.update(cx, |s, cx| s.load_keys(cx));
                    true
                });
                if !go_on.unwrap_or(false) {
                    return;
                }
            }
            let _ = this.update(cx, |v, cx| {
                if v.dev.mode_watch == ticket {
                    v.dev.restarting = false;
                    v.dev.restart_late = true;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Change, on the relay line: opens the field, holding the relay that was set here.
    fn devices_relay_change(&mut self, window: &mut gpui::Window, cx: &mut Context<Self>) {
        let app = self.app.read(cx);
        let mine = app
            .keys
            .node
            .as_ref()
            .filter(|n| n.relay_source.as_deref() == Some("settings"))
            .and_then(|n| n.relay.clone())
            .unwrap_or_default();
        self.dev.relay_open = true;
        self.dev.relay_err = None;
        self.dev_relay.update(cx, |f, cx| {
            f.set_value(mine, window, cx);
            f.focus(window, cx);
        });
        cx.notify();
    }

    pub(super) fn devices_relay_edited(&mut self, cx: &mut Context<Self>) {
        if self.dev.relay_err.take().is_some() {
            cx.notify();
        }
    }

    /// Save, on the relay's field: the node on this home computer takes the address (or none) and reconnects.
    pub(super) fn devices_relay_save(&mut self, cx: &mut Context<Self>) {
        if self.dev.relay_busy || !self.dev.relay_open {
            return;
        }
        let url = match keys::custom_relay(&self.dev_relay.read(cx).value()) {
            Ok(u) => u,
            Err(e) => {
                self.dev.relay_err = Some(e);
                cx.notify();
                return;
            }
        };
        self.save_connection(url, cx);
    }

    fn save_connection(&mut self, url: String, cx: &mut Context<Self>) {
        if self.dev.relay_busy {
            return;
        }
        self.dev.relay_busy = true;
        self.dev.relay_err = None;
        cx.notify();
        let node = self.app.read(cx).node.clone();
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { node.set_relay(&url) }).await;
            let _ = this.update(cx, |v, cx| {
                v.dev.relay_busy = false;
                match res {
                    Ok(()) => {
                        v.dev.relay_open = false;
                        v.app.update(cx, |s, cx| s.load_keys(cx));
                    }
                    Err(e) => {
                        v.dev.relay_err = Some(format!("Couldn't save the relay address. {e} Check it and try again."))
                    }
                }
                cx.notify();
            });
            // The node reconnects with the new relay: one more look, so the line says whether it connected.
            cx.background_executor().timer(Duration::from_secs(3)).await;
            let _ = this.update(cx, |v, cx| v.app.update(cx, |s, cx| s.load_keys(cx)));
        })
        .detach();
    }

    /// Pair this computer: the app is connected by address already, so it asks the home computer for a code and
    /// hands it to this computer's node itself. Nothing to type.
    fn devices_pair_here(&mut self, cx: &mut Context<Self>) {
        if self.dev.pairing {
            return;
        }
        self.dev.pairing = true;
        self.dev.pair_err = None;
        let replace = std::mem::take(&mut self.dev.pair_replace);
        cx.notify();
        let (core, node) = {
            let app = self.app.read(cx);
            (app.core.clone(), app.node.clone())
        };
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let offer = core.pair_device().map_err(|e| {
                        (format!("Couldn't start pairing. {e} Check your home computer and try again."), false)
                    })?;
                    // The link carries where home is; the code alone has to find it first.
                    let input = if offer.link.is_empty() { keys::group_code(&offer.code) } else { offer.link };
                    let name = keys::this_computer();
                    let (tries, pause) = (keys::HOME_HERE_TRIES, keys::HOME_HERE_PAUSE);
                    keys::join_home(&*node, &input, name.as_deref(), &[], replace, tries, pause).map_err(|e| {
                        let p = keys::join_problem(&e);
                        (p.says(), p == keys::JoinProblem::OtherHome)
                    })
                })
                .await;
            let _ = this.update(cx, |v, cx| {
                v.dev.pairing = false;
                match res {
                    Ok((joined, here)) => {
                        v.devices_load(cx);
                        v.app.update(cx, |s, cx| {
                            s.paired_home(joined.home_id.as_deref());
                            s.load_keys(cx);
                            // From now on the node carries the home computer to a port on this computer (the one
                            // it says): the app knows that address too, so it keeps working once the network port
                            // closes.
                            let _ = s.use_server(&here, cx);
                        });
                    }
                    Err((e, other_home)) => (v.dev.pair_err, v.dev.pair_replace) = (Some(e), other_home),
                }
                cx.notify();
            });
        })
        .detach();
    }

    // ---------- the page ----------

    pub(super) fn devices(&self, t: &Theme, cx: &Context<Self>) -> AnyElement {
        let now = AppState::now();
        let k = self.app.read(cx).keys.clone();
        // While keys are off nothing is paired: the line says what turning them on brings.
        let sub = keys::devices_intro(k.on());
        let page = div().child(Self::head(t, "Devices", sub));
        if !k.on() && (k.can_turn_on() || self.dev.turning || self.dev.restarting) {
            return page.child(self.devices_turn_on_card(t, cx)).into_any_element();
        }
        let held = self.dev.held.as_ref().filter(|_| k.joined()).map(|h| self.devices_held(t, h, now, cx));
        if !k.on() && held.is_some() {
            // This computer joined a home and the home computer has not been asked yet this run (it is away):
            // what this computer holds is all there is to show.
            return div()
                .child(Self::head(t, "Devices", keys::DEVICES_INTRO_AWAY))
                .child(div().mt(px(-14.)).children(held))
                .into_any_element();
        }
        if !k.on() {
            // The page was open when keys went off (or the server changed): nothing to list.
            return page
                .child(
                    ui::wrap("This home computer accepts connections by address only.")
                        .text_size(crate::ui::font(13.))
                        .text_color(t.dim),
                )
                .into_any_element();
        }
        let rows = match &self.dev.devices {
            Some(Ok(list)) => Some(keys::device_rows(list, now, k.node.as_ref())),
            _ => None,
        };
        page.children(self.dev.add.as_ref().map(|a| self.devices_add_card(t, a, now, cx)))
            .child(self.devices_head(t, rows.as_deref(), cx))
            .child(self.devices_list(t, rows.as_deref(), cx))
            .children(
                k.node
                    .as_ref()
                    .filter(|n| k.home_here() && n.relay.is_none())
                    .and_then(keys::home_address)
                    .map(|addr| self.devices_address(t, &addr, "dev-addr-copy", now, cx)),
            )
            .when(k.offer_join(), |d| d.child(self.devices_here(t, cx)))
            .children(held)
            .children(k.server.as_ref().and_then(|r| keys::moving(r, now)).map(|m| self.devices_moving(t, &m, now, cx)))
            .when(k.only(), |d| {
                d.child(
                    div()
                        .mt(px(18.))
                        .flex()
                        .items_start()
                        .gap(px(8.))
                        .text_size(crate::ui::font(12.5))
                        .text_color(t.dim)
                        .child(div().pt(px(2.)).child(ui::icon("lock", 13., t.faint)))
                        .child(
                            ui::wrap("The network port is closed. This home computer answers paired devices only.")
                                .line_height(relative(1.45)),
                        ),
                )
            })
            .into_any_element()
    }

    /// On a computer that joined a home: the list of devices it holds, how old its copy is, and Block or
    /// Unblock on each device it could answer. It is what this computer goes by while the home computer is
    /// away, so it shows then too.
    fn devices_held(&self, t: &Theme, held: &HeldList, now: f64, cx: &Context<Self>) -> AnyElement {
        let mut col = div().w_full().flex().flex_col();
        for (i, d) in held.devices.iter().enumerate() {
            col = col.child(self.devices_held_row(t, d, i, cx));
        }
        if held.devices.iter().any(HeldDevice::can_block) {
            col = col.child(
                ui::wrap(keys::BLOCK_EXPLAINS)
                    .mt(px(10.))
                    .text_size(crate::ui::font(12.5))
                    .line_height(relative(1.5))
                    .text_color(t.dim),
            );
        }
        col = col.children(self.dev.block_err.as_ref().map(|e| div().mt(px(8.)).child(self.devices_trouble(t, e))));
        let body = keys::held_line(held, now);
        div()
            .mt(px(22.))
            .child(ui::setup_card(t, "laptop", keys::HELD_TITLE, body, Some(col.into_any_element())))
            .into_any_element()
    }

    fn devices_held_row(&self, t: &Theme, d: &HeldDevice, i: usize, cx: &Context<Self>) -> AnyElement {
        let busy = self.dev.blocking.as_deref() == Some(d.id.as_str());
        let (id, block) = (d.id.clone(), !d.blocked);
        let label = if d.blocked { "Unblock" } else { "Block" };
        let button = ui::ghost(t, SharedString::from(format!("dev-block-{i}")), Some(label), None)
            .h(crate::ui::font(28.))
            .px(px(8.))
            .when(busy, |b| b.opacity(0.6))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.devices_block(id.clone(), block, cx)));
        let tag = if d.home {
            Some("Home computer")
        } else if d.here {
            Some("This computer")
        } else if d.blocked {
            Some("Blocked here")
        } else {
            None
        };
        div()
            .min_h(crate::ui::font(36.))
            .py(px(4.))
            .flex()
            .items_center()
            .gap(px(10.))
            .when(i > 0, |r| r.border_t_1().border_color(t.line))
            .child(ui::icon(if d.phone { "phone" } else { "desktop" }, 16., t.dim))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        ui::wrap(d.name.clone())
                            .text_size(crate::ui::font(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if d.blocked { t.dim } else { t.ink }),
                    )
                    .children(tag.map(|w| ui::tag(t, w))),
            )
            .when(d.can_block(), |r| r.child(button))
            .into_any_element()
    }

    /// Keys are off, and this is the home computer: what keys are, in two sentences, and the button that turns
    /// them on. Then the server restarts and the page becomes the list, with Add a device.
    fn devices_turn_on_card(&self, t: &Theme, cx: &Context<Self>) -> AnyElement {
        let busy = self.dev.turning;
        let mut action = div().w_full().flex().flex_col().items_start().gap(px(10.));
        action = if self.dev.restarting {
            action.child(self.devices_waiting(t, "dev-turn-wait", keys::RESTARTING))
        } else {
            action.child(
                ui::primary_btn(t, "dev-turn-on", 32.)
                    .when(busy, |d| d.opacity(0.6).child(ui::spinner("dev-turn-spin", 13., t.on_accent)))
                    .child(if busy { keys::TURN_ON_BUSY } else { keys::TURN_ON_BUTTON })
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.devices_turn_on(cx))),
            )
        };
        action = action
            .children(self.dev.turn_no.as_ref().map(|no| self.devices_refusal(t, no, "dev-turn-cmd", cx)))
            .children(self.dev.turn_err.as_ref().map(|e| self.devices_trouble(t, e)))
            .when(self.dev.restart_late, |d| d.child(self.devices_late(t)));
        ui::setup_card(t, "key", keys::TURN_ON_TITLE, keys::TURN_ON_BODY, Some(action.into_any_element()))
            .into_any_element()
    }

    /// The spinner and what is being waited for.
    fn devices_waiting(&self, t: &Theme, id: &'static str, text: &'static str) -> AnyElement {
        div()
            .flex()
            .items_start()
            .gap(px(8.))
            .text_size(crate::ui::font(12.5))
            .text_color(t.ink2)
            .child(div().pt(px(2.)).child(ui::spinner(id, 13., t.dim)))
            .child(ui::wrap(text).line_height(relative(1.45)))
            .into_any_element()
    }

    /// The server did not come back in the time the page waits.
    fn devices_late(&self, t: &Theme) -> AnyElement {
        ui::wrap("Waiting for your home computer. This page updates automatically.")
            .text_size(crate::ui::font(12.5))
            .line_height(relative(1.45))
            .text_color(t.dim)
            .into_any_element()
    }

    /// What the server said instead of changing how devices connect: its sentence, everything that is in the
    /// way, and the command to run when it cannot restart itself.
    fn devices_refusal(&self, t: &Theme, no: &ModeRefusal, id: &'static str, cx: &Context<Self>) -> AnyElement {
        let now = AppState::now();
        let mut col = div().w_full().flex().flex_col().gap(px(8.)).child(
            ui::wrap(no.text.clone()).text_size(crate::ui::font(12.5)).line_height(relative(1.5)).text_color(t.ink2),
        );
        for b in &no.blockers {
            col = col.child(self.devices_bullet(t, b));
        }
        if let Some(command) = &no.command {
            let label = copy_label(self.dev.copied, Copied::Command, now);
            let text = command.clone();
            col = col.child(
                div()
                    .w_full()
                    .pl(px(12.))
                    .pr(px(6.))
                    .py(px(6.))
                    .rounded(px(ui::R_CTRL))
                    .bg(t.panel)
                    .border_1()
                    .border_color(t.line)
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_family(NUM)
                            .text_size(crate::ui::font(12.5))
                            .text_color(t.ink)
                            .child(ui::wrap(command.clone()).line_height(relative(1.45))),
                    )
                    .child(
                        ui::line_btn(t, id, 26.)
                            .text_size(crate::ui::font(12.))
                            .child(ui::icon(if label == "Copied" { "check" } else { "copy" }, 12., t.dim))
                            .child(label)
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.devices_copy_text(Copied::Command, text.clone(), cx)
                            })),
                    ),
            );
        }
        col.into_any_element()
    }

    /// One thing in a list of what is left, with its ring.
    fn devices_bullet(&self, t: &Theme, line: &str) -> AnyElement {
        div()
            .flex()
            .items_start()
            .gap(px(9.))
            .child(div().flex_none().mt(px(6.)).size(px(6.)).rounded_full().border_1().border_color(t.dim))
            .child(
                ui::wrap(line.to_string())
                    .text_size(crate::ui::font(12.5))
                    .line_height(relative(1.45))
                    .text_color(t.ink2),
            )
            .into_any_element()
    }

    pub(super) fn connections(&self, t: &Theme, cx: &Context<Self>) -> AnyElement {
        let app = self.app.read(cx);
        let mut card = div().flex().flex_col().gap(px(12.)).text_color(t.ink2).text_size(crate::ui::font(13.)).child(Self::head(
            t,
            "Connections",
            "Connect paired devices directly first. Change home, then save the same choice on each device before leaving the network.",
        ));
        if let Some((used, left)) = app.keys.server.as_ref().and_then(|r| r.relay_files) {
            card = card.child(ui::wrap(format!(
                "Relay files this month: {} MB used, {} MB left.",
                used / 1_000_000,
                left / 1_000_000
            )));
        }
        let unknown = keys::NodeStatus::default();
        let n = app.keys.node.as_ref().unwrap_or(&unknown);
        if app.keys.node.is_none() {
            card = card.child(ui::wrap("Can't reach the local helper. Check that it is running on this computer."));
        } else if !n.keys || n.role == keys::Role::Alone {
            card = card.child(ui::wrap("Address connections stay unchanged. They need a trusted network or Tailscale. Turn on device keys in Devices to use a relay."));
        }
        if n.relay_source.is_some() || n.relay.is_some() {
            card = card.child(
                ui::wrap(format!("Connection method for device keys: {}", keys::connection_label(n))).text_color(t.ink),
            );
        }
        if let Some(url) = &n.relay {
            card = card.child(ui::wrap(keys::relay_shown(url)));
            if n.relay_connected == Some(false) {
                card = card.child(ui::wrap("The relay isn't connected. Check its address and your network."));
            }
        }
        if let Some(home) = &n.home {
            card = card.child(ui::wrap(format!(
                "This connection: {}",
                home.path.map_or("Checking connection…", |p| p.says())
            )));
        }
        if n.role == keys::Role::Home
            && let Some(Ok(devices)) = &self.dev.devices
        {
            for device in devices {
                if let Some(path) = device.path {
                    card = card.child(ui::wrap(format!("{}: {}", device.name, path.says())));
                }
            }
        }
        if n.problems.iter().any(|p| p.text.starts_with("Home changed its relay")) {
            card = card.child(ui::wrap(
                "Home changed its relay. Check the new setting on your home computer before changing it here.",
            ));
        }
        let busy = self.dev.relay_busy;
        let locked = n.relay_source.as_deref() == Some("environment");
        if locked {
            card = card.child(ui::wrap("Remove SWITCHBOARD_RELAY from the helper's startup settings to change this."));
        }
        for (id, label, detail) in keys::CONNECTIONS {
            let unavailable = id == "switchboard" && keys::offered_relay().is_none();
            let mut row = div()
                .flex()
                .flex_col()
                .gap(px(5.))
                .child(ui::wrap(label).font_weight(FontWeight::SEMIBOLD).text_color(t.ink))
                .child(ui::wrap(if unavailable { keys::NO_RELAY } else { detail }));
            if !unavailable && !locked && !busy && app.keys.node.is_some() {
                let action = match id {
                    "custom" => "Enter relay address",
                    "switchboard" => "Use Switchboard relay",
                    "tailscale" => "Use Tailscale",
                    _ => "Use the same network",
                };
                row = row.child(div().flex().child(ui::ghost(t, id, Some(action), None).on_click(cx.listener(
                    move |this, _: &ClickEvent, window, cx| {
                        if id == "custom" {
                            this.devices_relay_change(window, cx);
                        } else {
                            this.save_connection(id.into(), cx);
                        }
                    },
                ))));
            }
            if id == "tailscale" {
                for (text, url) in keys::TAILSCALE_LINKS {
                    row = row.child(div().flex().child(
                        ui::ghost(t, text, Some(text), None).on_click(move |_: &ClickEvent, _, cx| cx.open_url(url)),
                    ));
                }
            }
            card = card.child(row);
        }
        if busy {
            card = card.child(ui::wrap("Saving connection…"));
        }
        if self.dev.relay_open && !locked {
            let field = div()
                .flex_1()
                .min_w(px(220.))
                .h(crate::ui::font(32.))
                .px(px(10.))
                .flex()
                .items_center()
                .rounded(px(ui::R_CTRL))
                .border_1()
                .border_color(if self.dev.relay_err.is_some() { t.bad } else { t.line2 })
                .bg(t.bg)
                .text_size(crate::ui::font(13.))
                .text_color(t.ink)
                .overflow_hidden()
                .child(div().flex_1().min_w_0().child(gpui_base::Input::new(&self.dev_relay)));
            let save = ui::line_btn(t, "dev-relay-save", 32.)
                .when(busy, |d| d.opacity(0.6))
                .child(if busy { "Saving" } else { "Use this relay" })
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.devices_relay_save(cx)));
            let cancel = ui::ghost(t, "dev-relay-cancel", Some("Cancel"), None)
                .h(crate::ui::font(32.))
                .px(px(10.))
                .text_size(crate::ui::font(12.5))
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.dev.relay_open = false;
                    this.dev.relay_err = None;
                    cx.notify();
                }));
            card = card
                .child(div().flex().flex_wrap().items_center().gap(px(6.)).child(field).child(save).child(cancel))
                .child(ui::wrap("Enter the HTTPS address of your relay."));
        }
        card.children(self.dev.relay_err.as_ref().map(|e| self.devices_trouble(t, e))).into_any_element()
    }

    /// This home computer's address, to type on a computer that joins with a link that has no relay in it.
    fn devices_address(&self, t: &Theme, addr: &str, id: &'static str, now: f64, cx: &Context<Self>) -> AnyElement {
        let label = copy_label(self.dev.copied, Copied::Address, now);
        let text = addr.to_string();
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(px(10.))
            .gap_y(px(6.))
            .text_size(crate::ui::font(12.5))
            .text_color(t.dim)
            .child("This computer's address")
            .child(div().font_family(NUM).text_color(t.ink).child(addr.to_string()))
            .child(
                ui::line_btn(t, id, 26.)
                    .text_size(crate::ui::font(12.))
                    .child(ui::icon(if label == "Copied" { "check" } else { "copy" }, 12., t.dim))
                    .child(label)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.devices_copy_text(Copied::Address, text.clone(), cx)
                    })),
            )
            .into_any_element()
    }

    /// This computer reaches the server by address and its node has no key with it yet: one button pairs it.
    fn devices_here(&self, t: &Theme, cx: &Context<Self>) -> AnyElement {
        let busy = self.dev.pairing;
        let action = div()
            .w_full()
            .flex()
            .flex_col()
            .items_start()
            .gap(px(8.))
            .child(
                ui::setup_btn(
                    t,
                    "dev-pair-here",
                    match (busy, self.dev.pair_replace) {
                        (true, _) => "Pairing",
                        (false, true) => "Replace pairing",
                        (false, false) => "Pair this computer",
                    },
                )
                .when(busy, |d| d.opacity(0.6))
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.devices_pair_here(cx))),
            )
            .children(self.dev.pair_err.as_ref().map(|e| self.devices_trouble(t, e)));
        div()
            .mt(px(22.))
            .child(ui::setup_card(
                t,
                "laptop",
                "Connected by address",
                "Pair this computer to give it its own key. Switchboard gets a pairing link or code and uses it for you.",
                Some(action.into_any_element()),
            ))
            .into_any_element()
    }

    /// "3 devices" and Add a device.
    fn devices_head(&self, t: &Theme, rows: Option<&[DeviceRow]>, cx: &Context<Self>) -> AnyElement {
        let adding = self.dev.add.is_some();
        let asking = self.dev.asking;
        let add = ui::primary_btn(t, "dev-add", 32.)
            .when(asking, |d| d.opacity(0.6))
            .child(if asking {
                ui::spinner("dev-add-spin", 13., t.on_accent)
            } else {
                ui::icon("plus", 13., t.on_accent).into_any_element()
            })
            .child(if asking { "Starting pairing" } else { "Add a device" })
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.devices_add(cx)));
        div()
            .when(adding, |d| d.mt(px(22.)))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .min_h(crate::ui::font(32.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(crate::ui::font(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.ink2)
                            .child(match rows {
                                // The empty card below says "No devices yet", so the heading does not say it too.
                                Some(r) if !r.is_empty() => keys::device_count(r.len()),
                                _ => "Paired devices".to_string(),
                            }),
                    )
                    .when(!adding, |d| d.child(add)),
            )
            .children(
                self.dev
                    .add_err
                    .as_ref()
                    .map(|e| self.devices_trouble(t, &format!("Couldn't create a pairing link. {e} Try again."))),
            )
            .children(self.dev.error.as_ref().map(|e| self.devices_trouble(t, e)))
            .children(
                self.dev
                    .notes
                    .lines()
                    .into_iter()
                    .map(|l| ui::wrap(l).text_size(crate::ui::font(12.5)).text_color(t.ink2)),
            )
            .children(self.dev.notes.claimed.as_ref().map(|line| {
                let busy = self.dev.staying;
                let confirm = self.dev.stay_confirm.is_some();
                div()
                    .p(px(10.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(t.bad)
                    .bg(t.bg2)
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(ui::wrap(line.clone()).text_size(crate::ui::font(12.5)).text_color(t.ink))
                    .children(self.dev.stay_err.as_ref().map(|e| self.devices_trouble(t, e)))
                    .when(confirm, |d| {
                        d.child(
                            ui::wrap(
                                "The other home will step back when it reconnects. Keep the home you are connected to?",
                            )
                            .text_color(t.ink),
                        )
                    })
                    .when(self.dev.notes.claim_pair.is_some(), |d| {
                        d.child(
                            div().flex().child(
                                ui::line_btn(t, "devices-home-stay", 28.)
                                    .px(px(12.))
                                    .text_size(crate::ui::font(12.5))
                                    .child(if busy {
                                        "Settling..."
                                    } else if confirm {
                                        "Confirm this home"
                                    } else {
                                        "This one stays home"
                                    })
                                    .when(!busy, |b| {
                                        b.on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                            this.devices_home_stay(cx);
                                        }))
                                    }),
                            ),
                        )
                    })
            }))
            .into_any_element()
    }

    /// One line that says what went wrong, in the page's red.
    pub(super) fn devices_trouble(&self, t: &Theme, text: &str) -> AnyElement {
        div()
            .flex()
            .items_start()
            .gap(px(8.))
            .text_size(crate::ui::font(12.5))
            .text_color(t.bad)
            .child(div().pt(px(2.)).child(ui::icon("warn", 13., t.bad)))
            .child(ui::wrap(text.to_string()).line_height(relative(1.45)))
            .into_any_element()
    }

    fn devices_list(&self, t: &Theme, rows: Option<&[DeviceRow]>, cx: &Context<Self>) -> AnyElement {
        let rows = match (&self.dev.devices, rows) {
            (None, _) => {
                return div()
                    .mt(px(8.))
                    .child(ui::loading(t, "dev-loading", "Loading paired devices"))
                    .into_any_element();
            }
            (Some(Err(e)), _) => {
                return div()
                    .mt(px(8.))
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(px(10.))
                    .child(self.devices_trouble(t, &format!("Couldn't load paired devices. {e}")))
                    .child(
                        ui::line_btn(t, "dev-retry", 30.)
                            .aria_label("Try again")
                            .child("Try again")
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.devices_load(cx))),
                    )
                    .into_any_element();
            }
            (_, Some(rows)) => rows,
            _ => return div().into_any_element(),
        };
        if rows.is_empty() {
            return div()
                .mt(px(8.))
                .child(ui::setup_card(
                    t,
                    "key",
                    "No paired devices yet",
                    "Choose Add a device. Use the link, QR code or available short code on the other device.",
                    None,
                ))
                .into_any_element();
        }
        let mut card =
            div().mt(px(8.)).rounded(px(ui::R_CARD)).border_1().border_color(t.line).bg(t.bg).flex().flex_col();
        for (i, r) in rows.iter().enumerate() {
            card = card.child(self.devices_row(t, r, i, cx));
        }
        card.into_any_element()
    }

    fn devices_row(&self, t: &Theme, r: &DeviceRow, i: usize, cx: &Context<Self>) -> AnyElement {
        let computer = self
            .dev
            .devices
            .as_ref()
            .and_then(|v| v.as_ref().ok())
            .and_then(|list| list.iter().find(|d| d.id == r.id))
            .filter(|d| d.kind == "computer")
            .and_then(|d| d.machine.clone());
        let form = computer.as_deref().and_then(|n| self.row_of(n)).and_then(|m| m.form);
        let kind = if r.phone { r.kind } else { sb_core::model::computer_kind(form.as_deref()) };
        let open = self.dev.confirm.as_deref() == Some(r.id.as_str());
        let id = r.id.clone();
        let status = div()
            .flex_none()
            .flex()
            .flex_col()
            .items_end()
            .gap(px(2.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(crate::ui::font(12.5))
                    .text_color(if r.connected { t.ink2 } else { t.dim })
                    .when(r.connected, |d| d.child(div().flex_none().size(px(7.)).rounded_full().bg(t.warm)))
                    .child(r.seen.clone()),
            )
            .children(r.path.map(|p| div().text_size(crate::ui::font(12.)).text_color(t.faint).child(p)));
        let remove = ui::ghost(t, SharedString::from(format!("dev-rm-{i}")), Some("Remove"), None)
            .aria_label(format!("Remove {}", r.name))
            .h(crate::ui::font(28.))
            .px(px(8.))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.dev.confirm = Some(id.clone());
                this.dev.error = None;
                cx.notify();
            }));
        div()
            .px(px(14.))
            .py(px(12.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .when(i > 0, |d| d.border_t_1().border_color(t.line))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_x(px(12.))
                    .gap_y(px(8.))
                    .child(ui::icon(
                        if r.phone { "phone" } else { ui::machine_glyph(computer.as_deref().unwrap_or("")) },
                        22.,
                        t.dim,
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(180.))
                            .flex()
                            .flex_col()
                            .gap(px(3.))
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(
                                        ui::wrap(r.name.clone())
                                            .text_size(crate::ui::font(14.5))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(t.ink),
                                    )
                                    .when(r.here, |d| d.child(ui::tag(t, "This computer"))),
                            )
                            .child(
                                ui::wrap(format!("{}. {}", kind, r.paired))
                                    .text_size(crate::ui::font(12.5))
                                    .text_color(t.dim),
                            ),
                    )
                    .child(status)
                    .children(computer.clone().map(|machine| {
                        ui::line_btn(t, SharedString::from(format!("device-kind-{i}")), 30.)
                            .aria_label("Change kind")
                            .child("Change kind")
                            .on_click(cx.listener(move |v, _: &ClickEvent, _, cx| v.open_machine(machine.clone(), cx)))
                    }))
                    .when(r.phone || computer.is_some(), |row| {
                        let (id, name) = (r.id.clone(), r.edit_name.clone());
                        row.child(
                            ui::line_btn(t, SharedString::from(format!("rename-{i}")), 30.)
                                .aria_label("Rename")
                                .child("Rename")
                                .on_click(cx.listener(move |v, _: &ClickEvent, window, cx| {
                                    v.dev.editing = Some(id.clone());
                                    v.device_name.update(cx, |f, cx| {
                                        f.set_value(name.clone(), window, cx);
                                        f.focus(window, cx);
                                    });
                                    cx.notify();
                                })),
                        )
                    })
                    // The button keeps its place while the row is open, so nothing moves under the pointer.
                    .child(remove.when(open, |d| d.invisible())),
            )
            .when(self.dev.editing.as_ref() == Some(&r.id), |row| {
                let id = r.id.clone();
                row.child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(div().flex_1().child(gpui_base::Input::new(&self.device_name)))
                        .child(
                            ui::primary_btn(t, "save-phone", 30.).aria_label("Save name").child("Save name").on_click(
                                cx.listener(move |v, _: &ClickEvent, _, cx| {
                                    let name = v.device_name.read(cx).value().to_string();
                                    let core = v.app.read(cx).core.clone();
                                    let id = id.clone();
                                    let machine = computer.clone();
                                    let base = v.dev.listed_at(core.server().as_deref());
                                    cx.spawn(async move |this, cx| {
                                        let result = cx
                                        .background_executor()
                                        .spawn(async move {
                                            let Some(base) = base else {
                                                return Err(sb_core::CoreError::Bad(
                                                    "Check the paired devices again.".into(),
                                                ));
                                            };
                                            if core.server().as_deref() != Some(base.as_str()) {
                                                return Err(sb_core::CoreError::Bad(
                                                    "Check the paired devices again.".into(),
                                                ));
                                            }
                                            if let Some(machine) = machine {
                                                // A short machine name can exist on more than one home.
                                                let devices = core.keys_devices_at(&base)?;
                                                if core.server().as_deref() != Some(base.as_str())
                                                    || !paired_computer(&devices, &id, &machine)
                                                {
                                                    return Err(sb_core::CoreError::Bad(
                                                        "Check the paired devices again.".into(),
                                                    ));
                                                }
                                                let body =
                                                    serde_json::json!({"op":"rename","machine":machine,"label":name});
                                                core.machines_edit_at(&base, &body).map(|_| ())
                                            } else {
                                                core.rename_phone_at(&base, &id, &name)
                                            }
                                        })
                                        .await;
                                        let _ = this.update(cx, |v, cx| {
                                            v.dev.error = result.err().map(|e| format!("Could not save the name. {e}"));
                                            if v.dev.error.is_none() {
                                                v.dev.editing = None;
                                                v.devices_load(cx);
                                            }
                                            cx.notify();
                                        });
                                    })
                                    .detach();
                                }),
                            ),
                        )
                        .child(ui::line_btn(t, "cancel-phone", 30.).aria_label("Cancel").child("Cancel").on_click(
                            cx.listener(|v, _: &ClickEvent, _, cx| {
                                v.dev.editing = None;
                                cx.notify();
                            }),
                        )),
                )
            })
            .when(open, |d| d.child(self.devices_confirm(t, r, i, cx)))
            .into_any_element()
    }

    /// What removing this device does, and the two answers.
    fn devices_confirm(&self, t: &Theme, r: &DeviceRow, i: usize, cx: &Context<Self>) -> AnyElement {
        let busy = self.dev.removing.as_deref() == Some(r.id.as_str());
        let (id, here) = (r.id.clone(), r.here);
        let yes = ui::line_btn(t, SharedString::from(format!("dev-rm-yes-{i}")), 30.)
            .text_color(t.bad)
            .when(busy, |d| d.opacity(0.6))
            .aria_label(format!("Confirm removal of {}", r.name))
            .child(if busy { "Removing".to_string() } else { format!("Remove {}", r.name) })
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.devices_remove(id.clone(), here, cx)));
        let no = ui::ghost(t, SharedString::from(format!("dev-rm-no-{i}")), Some("Cancel"), None)
            .h(crate::ui::font(30.))
            .px(px(10.))
            .text_size(crate::ui::font(12.5))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.dev.confirm = None;
                cx.notify();
            }));
        div()
            .p(px(12.))
            .rounded(px(ui::R_CTRL))
            .bg(t.bad.alpha(if t.dark { 0.1 } else { 0.06 }))
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                ui::wrap(keys::remove_explains(r))
                    .text_size(crate::ui::font(12.5))
                    .line_height(relative(1.5))
                    .text_color(t.ink2),
            )
            .child(div().flex().flex_wrap().items_center().gap(px(6.)).child(yes).child(no))
            .into_any_element()
    }

    /// Add a device: the code, the link and its QR code, and the countdown. Then "paired", or "expired".
    fn devices_add_card(&self, t: &Theme, add: &Add, now: f64, cx: &Context<Self>) -> AnyElement {
        let view = keys::offer_view(&add.offer, add.paired.as_deref(), now);
        let done = |label: &'static str| {
            ui::ghost(t, "dev-add-done", Some(label), None)
                .h(crate::ui::font(30.))
                .px(px(10.))
                .text_size(crate::ui::font(12.5))
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.dev.add = None;
                    this.dev.watch += 1;
                    cx.notify();
                    // The computer that just paired: its folder is asked for now that the card has been read.
                    if let Some(machine) = this.dev.folder_wait.release() {
                        this.app.update(cx, |s, _| s.root_was_asked(&machine));
                        this.open_machine(machine, cx);
                    }
                }))
        };
        let card = div().p(px(20.)).rounded(px(ui::R_CARD)).border_1().border_color(t.line).bg(t.bg);
        if let OfferView::Paired(name) = &view {
            return card
                .flex()
                .items_start()
                .gap(px(14.))
                .child(
                    div()
                        .flex_none()
                        .size(px(34.))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(t.warm.alpha(if t.dark { 0.18 } else { 0.12 }))
                        .child(ui::icon("check", 17., t.warm)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(3.))
                        .child(
                            ui::wrap(format!("{name} is paired"))
                                .text_size(crate::ui::font(15.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.ink),
                        )
                        .child(
                            ui::wrap(match &add.computer {
                                Some(machine) => format!("Preview shared setup for {machine}."),
                                None => "See the paired devices below.".to_owned(),
                            })
                            .text_size(crate::ui::font(12.5))
                            .line_height(relative(1.45))
                            .text_color(t.dim),
                        )
                        .child(
                            div()
                                .mt(px(10.))
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(px(6.))
                                .child(
                                    ui::line_btn(t, "dev-add-more", 30.)
                                        .aria_label("Add another device")
                                        .child("Add another device")
                                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.devices_add(cx))),
                                )
                                .when(add.computer.is_some(), |row| {
                                    row.child(
                                        ui::line_btn(t, "dev-share-setup", 30.)
                                            .aria_label("Preview shared setup")
                                            .child("Preview shared setup")
                                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                                if let Some(target) =
                                                    this.dev.add.as_ref().and_then(|card| card.computer.clone())
                                                {
                                                    this.shared.setup = Some(target);
                                                    this.go(super::Section::SharedFiles, cx);
                                                }
                                            })),
                                    )
                                })
                                .child(done("Done")),
                        ),
                )
                .into_any_element();
        }
        let expired = view == OfferView::Expired;
        let left = match view {
            OfferView::Waiting(l) => l,
            _ => 0.,
        };
        // A home computer without a relay gives no short code: the link and its QR code are the way in.
        let no_code = add.offer.code.is_empty();
        let (a, b) = code_halves(&add.offer.code);
        let ink = if expired { t.faint } else { t.ink };
        let half = |s: &str| {
            div().flex().children(s.chars().map(|c| div().w(px(27.)).flex().justify_center().child(c.to_string())))
        };
        let code = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .font_family(NUM)
            .text_size(crate::ui::font(36.))
            .line_height(crate::ui::font(44.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(ink)
            .child(half(&a))
            .when(!b.is_empty(), |d| {
                // As dark as the letters are when the code has run out, and never fainter than the words under it.
                d.child(div().flex_none().w(px(14.)).h(px(3.)).rounded(px(1.5)).bg(if expired {
                    t.faint
                } else {
                    t.dim
                }))
                .child(half(&b))
            });
        let (words, clock) = keys::offer_parts(left);
        let count = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .text_size(crate::ui::font(12.5))
            .text_color(t.dim)
            .child(ui::icon("clock", 13., t.faint))
            .child(words)
            .children(
                clock.map(|c| div().font_family(NUM).text_size(crate::ui::font(12.)).text_color(t.ink2).child(c)),
            );
        let buttons = if expired {
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.))
                .child(
                    ui::primary_btn(t, "dev-add-new", 30.)
                        .when(self.dev.asking, |d| d.opacity(0.6))
                        .child(if no_code { "Get a new link" } else { "Get a new code" })
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.devices_add(cx))),
                )
                .child(done("Close"))
        } else {
            let copy = |id: &'static str, which: Copied| {
                let label = copy_label(self.dev.copied, which, now);
                ui::line_btn(t, id, 30.)
                    .child(ui::icon(if label == "Copied" { "check" } else { "copy" }, 13., t.dim))
                    .child(label)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.devices_copy(which, cx)))
            };
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.))
                .when(!no_code, |d| d.child(copy("dev-copy-code", Copied::Code)))
                .when(!add.offer.link.is_empty(), |d| d.child(copy("dev-copy-link", Copied::Link)))
                .child(done("Done"))
        };
        let words = div()
            .flex_1()
            .min_w(px(280.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_size(crate::ui::font(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.ink2)
                            .child(if no_code { "One-time pairing link" } else { "One-time pairing code" }),
                    )
                    .when(!no_code, |d| d.child(code))
                    .child(count),
            )
            .child(
                ui::wrap(if expired {
                    "This pairing invitation expired. Get a new one to try again."
                } else if no_code {
                    keys::NO_CODE
                } else {
                    keys::OFFER_HOW
                })
                .max_w(px(400.))
                .text_size(crate::ui::font(12.5))
                .line_height(relative(1.5))
                .text_color(t.dim),
            )
            .children(
                self.app
                    .read(cx)
                    .keys
                    .node
                    .as_ref()
                    .filter(|n| no_code && !expired && n.role == keys::Role::Home)
                    .and_then(keys::home_address)
                    .map(|a| self.devices_address(t, &a, "dev-add-addr-copy", now, cx)),
            )
            .child(buttons);
        card.flex()
            .flex_wrap()
            .items_center()
            .gap_x(px(24.))
            .gap_y(px(18.))
            .child(words)
            .children(add.qr.as_ref().map(|qr| {
                div()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(8.))
                    .when(expired, |d| d.opacity(0.25))
                    .child(crate::qr::tile(t, qr, QR_SIDE))
                    .child(div().text_size(crate::ui::font(11.5)).text_color(t.faint).child("Scan to pair"))
            }))
            .into_any_element()
    }

    /// Moving to keys: what is left before the network port can close, or that it can.
    fn devices_moving(&self, t: &Theme, m: &Moving, now: f64, cx: &Context<Self>) -> AnyElement {
        let mut col = div().w_full().flex().flex_col().gap(px(8.));
        for line in &m.left {
            col = col.child(self.devices_bullet(t, line));
        }
        let can_switch = self.app.read(cx).keys.server.as_ref().is_some_and(|r| r.switch);
        if m.ready {
            col = col.child(
                ui::wrap(keys::CLOSE_EXPLAINS)
                    .text_size(crate::ui::font(12.5))
                    .line_height(relative(1.5))
                    .text_color(t.ink2),
            );
            col = match keys::CLOSE_PORT_ROUTE.filter(|_| can_switch) {
                Some(_) if self.dev.restarting => col.child(self.devices_waiting(t, "dev-close-wait", keys::CLOSING)),
                Some(_) => {
                    let armed = self.dev.close_armed.is_some_and(|at| now - at < super::ARM_FOR);
                    col.child(
                        div().mt(px(2.)).flex().child(
                            ui::line_btn(t, "dev-close-port", 32.)
                                .when(armed, |d| d.text_color(t.bad))
                                .when(self.dev.closing, |d| d.opacity(0.6))
                                .child(ui::icon("lock", 13., if armed { t.bad } else { t.dim }))
                                .child(if armed { keys::CLOSE_BUTTON_ARMED } else { keys::CLOSE_BUTTON })
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.devices_close_port(cx))),
                        ),
                    )
                    .children(self.dev.close_no.as_ref().map(|no| self.devices_refusal(t, no, "dev-close-cmd", cx)))
                    .children(self.dev.close_err.as_ref().map(|e| self.devices_trouble(t, e)))
                    .when(self.dev.restart_late, |d| d.child(self.devices_late(t)))
                }
                // A server from before the route: no button, and how to do it by hand.
                None => col.child(
                    div()
                        .px(px(10.))
                        .py(px(8.))
                        .rounded(px(ui::R_CTRL))
                        .bg(t.panel)
                        .border_1()
                        .border_color(t.line)
                        .child(
                            ui::wrap(keys::CLOSE_BY_HAND)
                                .text_size(crate::ui::font(12.5))
                                .line_height(relative(1.5))
                                .text_color(t.dim),
                        ),
                ),
            };
        }
        div()
            .mt(px(22.))
            .child(ui::setup_card(
                t,
                if m.ready { "check" } else { "key" },
                m.title,
                m.body.clone(),
                Some(col.into_any_element()),
            ))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn opening_a_computer_stops_connection_polls(cx: &mut gpui::TestAppContext) {
        cx.update(crate::state::init_for_test);
        let w = cx.add_window(|window, cx| SettingsView::new(super::super::Section::Connections, window, cx));
        w.update(cx, |v, _, cx| {
            let before = v.dev.page_watch;
            v.open_machine("studio".into(), cx);
            assert_ne!(v.dev.page_watch, before);
        })
        .unwrap();
    }

    #[gpui::test]
    fn leaving_devices_drops_a_late_pairing_reply(cx: &mut gpui::TestAppContext) {
        cx.update(crate::state::init_for_test);
        let w = cx.add_window(|window, cx| SettingsView::new(super::super::Section::Devices, window, cx));
        w.update(cx, |v, _, cx| {
            v.devices_add(cx);
            assert!(v.dev.asking);
            v.devices_close();
            assert!(!v.dev.asking);
        })
        .unwrap();
        cx.run_until_parked();
        w.update(cx, |v, _, _| assert!(v.dev.add.is_none() && v.dev.add_err.is_none())).unwrap();
    }

    #[test]
    fn a_failed_lookup_is_not_an_empty_device_list() {
        let offer = PairOffer { expires: 10., ..Default::default() };
        let mut add = Add { offer, qr: None, known: None, paired: None, computer: None };
        let list = [Device { id: "one".into(), paired: 8., ..Default::default() }];
        assert!(add.joined(&list).is_none());
        add.known = Some(Vec::new());
        assert!(add.joined(&list).is_some());
    }

    #[test]
    fn simultaneous_joins_never_choose_a_setup_target() {
        let offer = PairOffer { expires: 10., ..Default::default() };
        let mut add = Add { offer, qr: None, known: Some(vec![]), paired: None, computer: None };
        let device = |id: &str| Device {
            id: id.into(),
            kind: "computer".into(),
            machine: Some(id.into()),
            paired: 8.,
            ..Default::default()
        };
        let list = [device("a"), device("b")];
        assert!(add.joined(&list).is_none());
        assert!(add.observe(&list[..1]));
        assert_eq!(add.computer.as_deref(), Some("a"));
        assert!(add.observe(&list));
        assert!(add.computer.is_none());
    }

    #[test]
    fn a_network_change_updates_the_same_invitation() {
        let base = "switchboard://pair/1?h=abc&s=example";
        let offer =
            PairOffer { expires: 10., link: format!("{base}&n=Home%20%28no%20address%29"), ..Default::default() };
        let mut add = Add { offer, qr: None, known: None, paired: None, computer: None };
        let mut node = keys::read_status(&serde_json::json!({"role":"home","id":"abc","addrs":["10.0.0.1:1234"]}));
        add.refresh_addresses(&node);
        let first = add.qr.clone().unwrap();
        node.addrs = vec!["10.0.0.2:1234".into()];
        add.refresh_addresses(&node);
        assert_ne!(first, add.qr.unwrap());
        assert_eq!(add.offer.link, format!("{base}&n=Home%20at%2010.0.0.2%3A1234"));
        assert_eq!(add.offer.expires, 10.);
    }

    #[test]
    fn an_expired_offer_yields_to_normal_refreshes() {
        let offer = PairOffer { expires: 10., ..Default::default() };
        let add = Add { offer, qr: None, known: Some(Vec::new()), paired: None, computer: None };
        assert!(add.waiting(9.));
        assert!(!add.waiting(10.));
        let device = |paired| Device { id: "one".into(), paired, ..Default::default() };
        assert!(add.joined(&[device(9.9)]).is_some());
        assert!(add.joined(&[device(11.)]).is_none());
    }

    #[test]
    fn a_matching_machine_name_alone_cannot_authorize_a_rename() {
        let devices =
            [Device { id: "one".into(), kind: "computer".into(), machine: Some("work".into()), ..Default::default() }];
        assert!(paired_computer(&devices, "one", "work"));
        assert!(!paired_computer(&devices, "two", "work"));
        assert!(!paired_computer(&devices, "one", "other"));
    }

    #[test]
    fn switching_home_clears_open_rename_and_rejects_stale_base() {
        let mut pane = Pane::default();
        assert_eq!(pane.listed_at(Some("http://home-a:8130")), None);
        pane.take_base("http://home-a:8130".into());
        pane.editing = Some("dev-1".into());
        pane.confirm = Some("dev-1".into());
        pane.removing = pane.confirm.clone();
        assert_eq!(pane.listed_at(Some("http://home-a:8130")).as_deref(), Some("http://home-a:8130"));
        assert_eq!(pane.listed_at(Some("http://home-b:8130")), None);
        pane.take_base("http://home-b:8130".into());
        assert!(pane.confirm.is_none() && pane.removing.is_none());
        assert_eq!(pane.editing, None);
    }

    #[gpui::test]
    fn only_the_confirmed_restore_warning_clears(cx: &mut gpui::TestAppContext) {
        cx.update(crate::state::init_for_test);
        let w = cx.add_window(|window, cx| SettingsView::new(super::super::Section::Connections, window, cx));
        w.update(cx, |v, _, cx| {
            v.dev.notes.claim_pair = Some("first".into());
            v.devices_home_stay(cx);
            let pair = v.dev.confirm_home().unwrap();
            v.dev.notes.claim_pair = Some("second".into());
            v.dev.notes.claimed = Some("Another home".into());
            v.dev.finish_stay(&pair, Ok(()));
            v.dev.finish_stay(&pair, Err("late".into()));
            assert_eq!(v.dev.notes.claimed.as_deref(), Some("Another home"));
            assert!(v.dev.stay_err.is_none());
            v.devices_home_stay(cx);
            let current = v.dev.confirm_home().unwrap();
            v.dev.finish_stay(&current, Ok(()));
            assert!(v.dev.notes.claimed.is_none() && v.dev.notes.claim_pair.is_none());
        })
        .unwrap();
        cx.update(|_| {});
    }

    #[test]
    fn settling_needs_two_clicks_for_the_same_pair() {
        let mut pane = Pane::default();
        assert_eq!(pane.confirm_home(), None);
        pane.notes.claim_pair = Some("first".into());
        assert_eq!(pane.confirm_home(), None);
        pane.notes.claim_pair = Some("second".into());
        assert_eq!(pane.confirm_home(), None);
        assert_eq!(pane.confirm_home().as_deref(), Some("second"));
        assert_eq!(pane.confirm_home(), None);
    }

    #[test]
    fn the_folder_question_waits_while_the_paired_card_shows() {
        // Add a device is showing its code, or "is paired": the new computer's page does not take its place.
        let mut wait = FolderWait::default();
        assert!(wait.hold(true, true, "workshop"));
        assert!(wait.hold(true, true, "workshop"), "asked again while it waits: still one question");
        // Done: the card goes, and the question is asked then.
        assert_eq!(wait.release(), Some("workshop".to_string()));
        assert_eq!(wait.release(), None, "once");
        // Nothing showing, or another page: it is asked at once, as before.
        assert!(!wait.hold(true, false, "workshop"));
        assert!(!wait.hold(false, true, "workshop"));
        assert_eq!(wait.release(), None);
        // The page was left with the card up: nothing jumps later, and the question is asked another time.
        assert!(wait.hold(true, true, "tower"));
        wait.forget();
        assert_eq!(wait.release(), None);
    }

    #[test]
    fn a_screenshot_hook_runs_on_the_first_list_only() {
        // SB_SHOT_DEVICES=remove: the list loads every few seconds, and the confirm opened once stays as it is left.
        let mut done = false;
        assert_eq!([first_time(&mut done), first_time(&mut done), first_time(&mut done)], [true, false, false]);
    }

    #[test]
    fn a_copy_button_says_copied_for_a_moment() {
        assert_eq!(copy_label(None, Copied::Code, 10.), "Copy code");
        assert_eq!(copy_label(None, Copied::Link, 10.), "Copy link");
        let pressed = Some((Copied::Code, 10.));
        assert_eq!(copy_label(pressed, Copied::Code, 10.5), "Copied");
        assert_eq!(copy_label(pressed, Copied::Link, 10.5), "Copy link", "only the one that was pressed");
        assert_eq!(copy_label(pressed, Copied::Code, 10.01 + COPIED_FOR), "Copy code");
        assert_eq!(copy_label(pressed, Copied::Code, 9.), "Copy code", "a clock that went back shows nothing odd");
    }

    #[test]
    fn a_code_is_drawn_in_two_halves() {
        assert_eq!(code_halves("ABCD-EFGH"), ("ABCD".to_string(), "EFGH".to_string()));
        assert_eq!(code_halves("abcdefgh"), ("ABCD".to_string(), "EFGH".to_string()));
        assert_eq!(code_halves("A"), ("A".to_string(), String::new()));
        assert_eq!(code_halves(""), (String::new(), String::new()));
    }

    #[test]
    fn the_buttons_that_change_how_devices_connect_use_the_servers_route() {
        // A server says it has the route in its readiness report; for one that does not, the page shows how to do
        // it by hand (`devices_moving`) and Devices stays out of the sidebar while keys are off.
        assert_eq!(keys::CLOSE_PORT_ROUTE, Some("/api/keys/mode"));
        assert_eq!(copy_label(None, Copied::Command, 1.), "Copy");
        assert_eq!(copy_label(None, Copied::Address, 1.), "Copy address");
        assert_eq!(copy_label(Some((Copied::Address, 1.)), Copied::Address, 1.5), "Copied");
    }
}
