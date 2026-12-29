//! The devices home has paired with: the allow list for the tunnel.
//!
//! `~/.local/share/switchboard/paired.json` (mode 600), beside the hub's nodes.json:
//! `{"v":1,"devices":[{"id","name","kind":"computer|phone","machine"?,"paired","via":"code|link|upgrade"}],
//! "removing"?:[{"machine","name"}],"gone"?:["id"]}`.
//!
//! It is a durable store (sb-core durable.rs) whose copy, `paired.json.bak`, always matches the last save. So a
//! list a power cut emptied comes back from the copy, and a device that was removed is gone from the copy in the
//! same save: falling back can never let a removed device in again. The same rule the hub's nodes.rs keeps.
//!
//! A computer that is removed still has a token at the hub until the hub forgets it. `removing` names those
//! computers, saved in the same write that takes the device off the list, so a removal that is only half done is
//! known after a restart, and after the list has moved to another home computer.
//!
//! `gone` names the devices that were removed last. A list from before a restore never lets one of them back in
//! (sb-node home.rs `adopt`): only pairing it again does. It moves with the home computer too.
//!
//! A list that cannot be read allows nobody. One that is there and will not open, or was written by a newer
//! version, is also not written until it reads, so a list this program could not see is never replaced by an
//! empty one.

use crate::identity::DeviceId;
use sb_core::durable::{Bak, Status, Store};
use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

/// The file format this version reads and writes.
pub const VERSION: u32 = 1;
pub const NAME_MAX: usize = 64;

/// Where the list lives for the user whose home folder is `home`.
pub fn paired_path(home: &Path) -> PathBuf {
    home.join(".local/share/switchboard/paired.json")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Computer,
    Phone,
}

/// How the device was paired.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Via {
    Code,
    Link,
    /// A computer that was already linked with a token, paired when home turned keys on.
    Upgrade,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Device {
    pub id: DeviceId,
    #[serde(default)]
    pub name: String,
    pub kind: Kind,
    /// The hub's name for the computer, when it is one that runs chats.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
    /// When, in seconds since 1970.
    #[serde(default)]
    pub paired: u64,
    pub via: Via,
}

/// A computer that was removed and whose token the hub has not forgotten yet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Removing {
    /// The hub's name for it.
    pub machine: String,
    /// What the person calls it.
    #[serde(default)]
    pub name: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct PairedFile {
    v: u32,
    #[serde(default)]
    devices: Vec<Device>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    removing: Vec<Removing>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    gone: Vec<DeviceId>,
}

#[derive(Default)]
struct State {
    pending_rollback: bool,
    list: Vec<Device>,
    removing: Vec<Removing>,
    gone: Vec<DeviceId>,
    /// Why the list could not be read, while it still cannot be. Nothing is written until it reads.
    unread: Option<String>,
    /// The file was damaged, has been put aside and had no good copy: the next save is the first of a new list.
    lost: bool,
    /// What `load` has to tell the user, once.
    note: Option<String>,
}

pub struct Paired {
    store: Store,
    state: Mutex<State>,
}

impl Paired {
    /// The list in `path`. Never fails: a list that cannot be read is an empty one that allows nobody, and
    /// `trouble` says why.
    pub fn load(path: &Path) -> Paired {
        let store = Store::new(path).private().bak(Bak::Fresh);
        let state = read(&store);
        Paired { store, state: Mutex::new(state) }
    }

    pub fn path(&self) -> &Path {
        self.store.path()
    }

    fn state(&self) -> MutexGuard<'_, State> {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if s.unread.is_some() {
            // a file that would not open at the start may open by now
            let mut next = read(&self.store);
            if next.unread.is_some() {
                next.note = s.note.take(); // still unread: already said, or still to say
            }
            *s = next;
        }
        s
    }

    /// Something the user should be told about the file, once: it was recovered from its copy, lost, or cannot
    /// be read.
    pub fn trouble(&self) -> Option<String> {
        self.state().note.take()
    }

    /// The list could not be read and still cannot: a device that is refused may be a paired one.
    pub fn unread(&self) -> bool {
        self.state().unread.is_some()
    }

    pub fn list(&self) -> Vec<Device> {
        self.state().list.clone()
    }

    /// The list, or why it could not be read. For whoever takes a device that is not listed for one that was
    /// removed: `list` is empty in both cases.
    pub fn read_list(&self) -> Result<Vec<Device>, String> {
        let s = self.state();
        match &s.unread {
            Some(why) => Err(why.clone()),
            None => Ok(s.list.clone()),
        }
    }

    pub fn get(&self, id: &DeviceId) -> Option<Device> {
        self.state().list.iter().find(|d| d.id == *id).cloned()
    }

    /// Whether the peer with this public key may open a tunnel.
    pub fn allows(&self, id: &[u8; 32]) -> bool {
        self.state().list.iter().any(|d| d.id.0 == *id)
    }

    /// Adds a device, in place of any with the same id. It is on disk when this returns Ok.
    pub fn add(&self, device: Device) -> io::Result<()> {
        self.insert(device, false)
    }

    /// An automatic upgrade may only fill an unclaimed place on the list.
    pub fn add_from_walk(&self, device: Device) -> io::Result<()> {
        self.insert(device, true)
    }

    fn insert(&self, device: Device, automatic: bool) -> io::Result<()> {
        let device = Device {
            name: crate::clean(&device.name, NAME_MAX),
            machine: device.machine.filter(|m| crate::valid_machine(m)),
            ..device
        };
        let mut s = self.state();
        if automatic
            && (device.machine.is_none()
                || s.gone.contains(&device.id)
                || s.list.iter().any(|d| d.id == device.id || d.machine == device.machine)
                || s.removing.iter().any(|r| Some(&r.machine) == device.machine.as_ref()))
        {
            return Err(io::Error::other("The pairing changed. Use a new code to pair this computer."));
        }
        let mut next: Vec<Device> = s.list.iter().filter(|d| d.id != device.id).cloned().collect();
        let gone = s.gone.iter().filter(|id| **id != device.id).copied().collect();
        next.push(device);
        let removing = s.removing.clone();
        self.save(&mut s, next, removing, gone)
    }

    /// Renames a paired device in place, keeping its key, kind, machine, and timestamps intact.
    /// Returns Ok(false) when no device with `id` is listed.
    pub fn rename(&self, id: &DeviceId, name: &str) -> io::Result<bool> {
        let clean = crate::clean(name, NAME_MAX);
        if clean.is_empty() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "name is empty"));
        }
        let mut s = self.state();
        if s.unread.is_none() && !s.list.iter().any(|d| d.id == *id) {
            return Ok(false);
        }
        let mut changed = false;
        let next: Vec<Device> = s
            .list
            .iter()
            .cloned()
            .map(|mut d| {
                if d.id == *id {
                    d.name = clean.clone();
                    changed = true;
                }
                d
            })
            .collect();
        if !changed && s.unread.is_none() {
            return Ok(false);
        }
        let removing = s.removing.clone();
        let gone = s.gone.clone();
        self.save(&mut s, next, removing, gone).map(|()| true)
    }

    /// Forgets a device: it is refused from now on, and it is gone from the copy too. Ok(false) when it was not
    /// in the list. Its token at the hub, if it has one, is not this list's to say anything about: see `expel`.
    pub fn remove(&self, id: &DeviceId) -> io::Result<bool> {
        self.take_off(id, false)
    }

    /// `remove`, for a device that must not get back in: a computer with a name at the hub is in `removing` from
    /// the same save on, until `forgotten`.
    pub fn expel(&self, id: &DeviceId) -> io::Result<bool> {
        self.take_off(id, true)
    }

    fn take_off(&self, id: &DeviceId, expel: bool) -> io::Result<bool> {
        let mut s = self.state();
        if s.unread.is_none() && !s.list.iter().any(|d| d.id == *id) {
            return Ok(false);
        }
        let mut removing = s.removing.clone();
        if expel
            && let Some(d) = s.list.iter().find(|d| d.id == *id)
            && let Some(m) = &d.machine
            && !removing.iter().any(|r| r.machine == *m)
        {
            removing.push(Removing { machine: m.clone(), name: d.name.clone() });
        }
        let mut gone = s.gone.clone();
        if expel {
            gone.retain(|g| g != id);
            gone.push(*id);
        }
        let next: Vec<Device> = s.list.iter().filter(|d| d.id != *id).cloned().collect();
        self.save(&mut s, next, removing, gone).map(|()| true)
    }

    /// A pairing reply never arrived. Refuse a new identity immediately, even
    /// if storage is down. A replacement keeps the previous device record.
    pub fn undo_join(&self, id: &DeviceId, before: Option<Device>) -> io::Result<()> {
        let mut s = self.state();
        let Some(i) = s.list.iter().position(|d| d.id == *id) else { return Ok(()) };
        let added = s.list.remove(i);
        if let Some(machine) = added.machine
            && !s.removing.iter().any(|r| r.machine == machine)
        {
            s.removing.push(Removing { machine, name: added.name });
        }
        if let Some(old) = before.filter(|d| d.id == *id) {
            s.list.push(old);
        } else {
            s.gone.push(*id);
        }
        s.pending_rollback = true;
        self.flush_rollback(&mut s)
    }

    pub fn retry_rollback(&self) -> io::Result<()> {
        self.flush_rollback(&mut self.state())
    }

    fn flush_rollback(&self, s: &mut State) -> io::Result<()> {
        if s.pending_rollback {
            let (list, removing, gone) = (s.list.clone(), s.removing.clone(), s.gone.clone());
            self.save(s, list, removing, gone)?;
        }
        Ok(())
    }

    /// Whether this device was removed, and not paired again since.
    pub fn gone(&self, id: &DeviceId) -> bool {
        self.state().gone.contains(id)
    }

    /// The computers that were removed and that the hub still has to forget.
    pub fn removing(&self) -> Vec<Removing> {
        self.state().removing.clone()
    }

    /// The hub has forgotten this computer's token: the removal is complete.
    pub fn forgotten(&self, machine: &str) -> io::Result<()> {
        let mut s = self.state();
        if !s.removing.iter().any(|r| r.machine == machine) {
            return Ok(());
        }
        let removing: Vec<Removing> = s.removing.iter().filter(|r| r.machine != machine).cloned().collect();
        let (list, gone) = (s.list.clone(), s.gone.clone());
        self.save(&mut s, list, removing, gone)
    }

    fn save(&self, s: &mut State, next: Vec<Device>, removing: Vec<Removing>, gone: Vec<DeviceId>) -> io::Result<()> {
        if let Some(why) = &s.unread {
            return Err(io::Error::other(format!(
                "{} could not be read ({why}), so it is not being changed",
                self.store.path().display()
            )));
        }
        let file = PairedFile { v: VERSION, devices: next, removing, gone };
        self.store.put_json(&file, s.lost)?;
        s.pending_rollback = false;
        s.lost = false;
        (s.list, s.removing, s.gone) = (file.devices, file.removing, file.gone);
        Ok(())
    }
}

fn read(store: &Store) -> State {
    let path = store.path().display();
    #[derive(Deserialize)]
    struct Format {
        v: u32,
    }
    match store.load(|raw| {
        serde_json::from_slice::<PairedFile>(raw).ok().or_else(|| {
            // A newer format may also have changed the shape of a device.
            let Format { v } = serde_json::from_slice(raw).ok()?;
            (v != VERSION).then(|| PairedFile { v, devices: vec![], removing: vec![], gone: vec![] })
        })
    }) {
        (Some(f), _) if f.v != VERSION => State {
            unread: Some(format!("it is version {}, and this program reads version {VERSION}", f.v)),
            note: Some(format!(
                "{path} was written by a newer version (format {}). No paired device is let in until this program \
                 is updated.",
                f.v
            )),
            ..State::default()
        },
        (Some(f), status) => State {
            note: (status == Status::Recovered).then(|| {
                let kept = store.kept().map(|k| format!(", and the file as it was is kept as {k}")).unwrap_or_default();
                format!(
                    "{path} could not be read: its last good copy is in use{kept}. A device paired or removed \
                     since that copy has to be done again."
                )
            }),
            list: f.devices,
            removing: f.removing,
            gone: f.gone,
            ..State::default()
        },
        (None, Status::Broken) => match store.kept() {
            // damaged, put aside, no copy: the list is lost, and the next pairing starts a new one
            Some(kept) => State {
                lost: true,
                note: Some(format!(
                    "{path} could not be read (kept as {kept}) and has no good copy. Every device has to be paired \
                     again."
                )),
                ..State::default()
            },
            // there, and it will not open: left exactly as it is
            None => State {
                unread: Some("it would not open".into()),
                note: Some(format!("{path} would not open. No paired device is let in until it can be read.")),
                ..State::default()
            },
        },
        (None, _) => State::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::DeviceKey;
    use crate::testing::scratch;
    use std::fs;

    fn device(name: &str, kind: Kind) -> Device {
        Device {
            id: DeviceKey::generate().id(),
            name: name.into(),
            kind,
            machine: None,
            paired: 1_795_000_000,
            via: Via::Code,
        }
    }

    fn ids(p: &Paired) -> Vec<DeviceId> {
        p.list().into_iter().map(|d| d.id).collect()
    }

    #[test]
    fn devices_are_saved_in_the_format_the_plan_gives() {
        let d = scratch("paired-format");
        let path = d.join("share/paired.json");
        let p = Paired::load(&path);
        assert!(p.list().is_empty() && p.trouble().is_none() && !p.unread());
        let mut mac = device("  Sam's\u{7} Netbook ", Kind::Computer);
        mac.machine = Some("netbook".into());
        mac.via = Via::Upgrade;
        let phone = Device { via: Via::Link, ..device("Phone", Kind::Phone) };
        p.add(mac.clone()).unwrap();
        p.add(phone.clone()).unwrap();

        let v: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            v,
            serde_json::json!({"v": 1, "devices": [
                {"id": mac.id.to_string(), "name": "Sam's Netbook", "kind": "computer", "machine": "netbook",
                 "paired": 1_795_000_000u64, "via": "upgrade"},
                {"id": phone.id.to_string(), "name": "Phone", "kind": "phone", "paired": 1_795_000_000u64,
                 "via": "link"},
            ]})
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for f in ["paired.json", "paired.json.bak"] {
                assert_eq!(fs::metadata(d.join("share").join(f)).unwrap().permissions().mode() & 0o777, 0o600);
            }
        }
        let again = Paired::load(&path);
        assert_eq!(ids(&again), [mac.id, phone.id]);
        assert!(again.allows(&mac.id.0) && again.allows(&phone.id.0));
        assert!(!again.allows(&DeviceKey::generate().id().0));
        assert_eq!(again.get(&mac.id).unwrap().machine.as_deref(), Some("netbook"));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn failed_pairing_rollback_retries_and_preserves_the_previous_device() {
        let d = scratch("undo-join");
        let path = d.join("paired.json");
        let p = Paired::load(&path);
        let old = device("old", Kind::Phone);
        p.add(old.clone()).unwrap();
        p.add(Device { name: "new".into(), ..old.clone() }).unwrap();
        p.undo_join(&old.id, Some(old.clone())).unwrap();
        assert_eq!(p.get(&old.id), Some(old.clone()));
        let other = device("other", Kind::Computer);
        p.add(Device { machine: Some("node".into()), ..other.clone() }).unwrap();
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        assert!(p.undo_join(&other.id, None).is_err());
        assert!(!p.allows(&other.id.0));
        fs::remove_dir(&path).unwrap();
        p.retry_rollback().unwrap();
        let saved = Paired::load(&path);
        assert_eq!(ids(&saved), vec![old.id]);
        assert!(saved.gone(&other.id));
        assert_eq!(saved.removing()[0].machine, "node");
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn pairing_again_replaces_the_device() {
        let d = scratch("paired-again");
        let p = Paired::load(&d.join("paired.json"));
        let a = device("old name", Kind::Computer);
        p.add(a.clone()).unwrap();
        p.add(Device { name: "new name".into(), machine: Some("Not A Machine".into()), ..a.clone() }).unwrap();
        let list = p.list();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name, "new name");
        assert_eq!(list[0].machine, None, "a computer name the hub would refuse is not stored");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_removed_device_never_returns_from_the_copy() {
        let d = scratch("paired-removed");
        let path = d.join("paired.json");
        let p = Paired::load(&path);
        let (a, b) = (device("a", Kind::Computer), device("b", Kind::Phone));
        p.add(a.clone()).unwrap();
        p.add(b.clone()).unwrap();
        assert!(p.remove(&a.id).unwrap());
        assert!(!p.remove(&a.id).unwrap(), "already gone");
        assert!(!p.allows(&a.id.0));
        let bak = fs::read_to_string(d.join("paired.json.bak")).unwrap();
        assert!(!bak.contains(&a.id.to_string()) && bak.contains(&b.id.to_string()), "{bak}");

        // a power cut leaves zeros where the list was
        fs::write(&path, [0u8; 300]).unwrap();
        let back = Paired::load(&path);
        assert_eq!(ids(&back), [b.id]);
        assert!(!back.allows(&a.id.0) && back.allows(&b.id.0));
        assert!(back.trouble().unwrap().contains("last good copy"));
        assert!(back.trouble().is_none(), "said once");
        assert!(!fs::read_to_string(&path).unwrap().contains(&a.id.to_string()));
        // A normal restart after recovery keeps the same membership.
        drop(back);
        let restarted = Paired::load(&path);
        assert!(!restarted.allows(&a.id.0));
        assert!(restarted.allows(&b.id.0));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_removed_computer_stays_noted_until_the_hub_has_forgotten_it() {
        let d = scratch("paired-removing");
        let path = d.join("paired.json");
        let p = Paired::load(&path);
        let mac = Device { machine: Some("laptop".into()), ..device("Laptop", Kind::Computer) };
        let phone = device("Phone", Kind::Phone);
        p.add(mac.clone()).unwrap();
        p.add(phone.clone()).unwrap();
        p.expel(&phone.id).unwrap();
        assert!(p.removing().is_empty(), "a phone has no token at the hub");
        p.remove(&mac.id).unwrap();
        assert!(p.removing().is_empty(), "a computer that becomes the home computer keeps its link");
        p.add(mac.clone()).unwrap();
        p.expel(&mac.id).unwrap();
        let waiting = vec![Removing { machine: "laptop".into(), name: "Laptop".into() }];
        assert_eq!(p.removing(), waiting);
        // it outlives the program, a damaged file and other changes to the list
        fs::write(&path, [0u8; 300]).unwrap();
        let p = Paired::load(&path);
        assert_eq!(p.removing(), waiting);
        p.add(phone).unwrap();
        assert_eq!(Paired::load(&path).removing(), waiting);
        let upgrade = Device { via: Via::Upgrade, ..mac.clone() };
        let other = Device { id: DeviceKey::generate().id(), ..upgrade.clone() };
        assert!(p.add_from_walk(other.clone()).is_err());
        p.forgotten("tower").unwrap();
        assert_eq!(p.removing(), waiting);
        p.forgotten("laptop").unwrap();
        assert!(p.removing().is_empty() && Paired::load(&path).removing().is_empty());
        assert!(!fs::read_to_string(&path).unwrap().contains("removing"));
        assert!(p.add_from_walk(upgrade.clone()).is_err());
        assert!(p.gone(&mac.id));
        p.add(mac.clone()).unwrap();
        assert!(p.add_from_walk(upgrade).is_err());
        assert!(p.add_from_walk(other).is_err());
        assert_eq!(p.get(&mac.id), Some(mac));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_new_key_can_upgrade_after_the_old_token_is_forgotten() {
        let path = scratch("paired-reinstall").join("paired.json");
        let p = Paired::load(&path);
        let old = Device { machine: Some("desk".into()), via: Via::Upgrade, ..device("Desk", Kind::Computer) };
        p.add_from_walk(old.clone()).unwrap();
        p.rename(&old.id, "Studio").unwrap();
        assert!(p.add_from_walk(old.clone()).is_err());
        assert_eq!(p.get(&old.id).unwrap().name, "Studio");
        p.expel(&old.id).unwrap();
        let other = Device { machine: Some("tower".into()), ..device("Desk", Kind::Computer) };
        p.add_from_walk(Device { via: Via::Upgrade, ..other }).unwrap();
        p.forgotten("desk").unwrap();
        let new = Device { id: DeviceKey::generate().id(), ..old.clone() };
        p.add_from_walk(new.clone()).unwrap();
        let p = Paired::load(&path);
        assert!(p.gone(&old.id));
        assert_eq!(p.get(&new.id), Some(new));
    }

    #[test]
    fn a_removed_device_is_remembered_until_it_is_paired_again() {
        let path = scratch("paired-gone").join("paired.json");
        let p = Paired::load(&path);
        let (phone, mac) = (device("Phone", Kind::Phone), device("Laptop", Kind::Computer));
        p.add(phone.clone()).unwrap();
        p.add(mac.clone()).unwrap();
        p.expel(&phone.id).unwrap();
        p.remove(&mac.id).unwrap();
        assert!(p.gone(&phone.id) && !p.gone(&mac.id), "one that becomes the home computer was not removed");
        let p = Paired::load(&path);
        assert!(p.gone(&phone.id));
        p.add(phone.clone()).unwrap();
        assert!(!p.gone(&phone.id) && !fs::read_to_string(&path).unwrap().contains("gone"));
        let mut s = p.state();
        s.gone = (0..256).map(|_| DeviceKey::generate().id()).collect();
        let first = s.gone[0];
        drop(s);
        p.expel(&phone.id).unwrap();
        let p = Paired::load(&path);
        assert!(p.gone(&phone.id) && p.gone(&first));
        let old = Device { id: first, machine: Some("desk".into()), via: Via::Upgrade, ..mac };
        assert!(p.add_from_walk(old).is_err());
    }

    #[test]
    fn a_cut_list_with_no_copy_lets_nobody_in_and_starts_over() {
        let d = scratch("paired-lost");
        let path = d.join("paired.json");
        let a = device("a", Kind::Computer);
        Paired::load(&path).add(a.clone()).unwrap();
        fs::write(&path, br#"{"v":1,"devices":[{"id":"#).unwrap();
        fs::remove_file(d.join("paired.json.bak")).unwrap();
        let p = Paired::load(&path);
        assert!(p.list().is_empty() && !p.allows(&a.id.0) && !p.unread());
        assert!(p.trouble().unwrap().contains("paired again"));
        assert_eq!(sb_core::durable::bads(&path).len(), 1, "the file as it was found is kept");
        // pairing is someone meaning it: the new list is written
        let b = device("b", Kind::Phone);
        p.add(b.clone()).unwrap();
        assert_eq!(ids(&Paired::load(&path)), [b.id]);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn renaming_a_device_persists_without_changing_its_other_fields() {
        let d = scratch("paired-rename");
        let path = d.join("paired.json");
        let phone = device("Old Phone", Kind::Phone);
        let other = device("Other", Kind::Computer);
        let p = Paired::load(&path);
        p.add(phone.clone()).unwrap();
        assert!(p.rename(&phone.id, "  Pocket Phone  ").unwrap());
        assert!(!p.rename(&other.id, "Nope").unwrap());
        assert!(p.rename(&phone.id, "   ").is_err());
        let reloaded = Paired::load(&path);
        let got = reloaded.get(&phone.id).expect("phone stays listed");
        assert_eq!(got.name, "Pocket Phone");
        assert_eq!(got.kind, Kind::Phone);
        assert_eq!(got.via, phone.via);
        assert_eq!(got.paired, phone.paired);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_list_from_a_newer_version_is_neither_used_nor_written() {
        let d = scratch("paired-newer");
        let path = d.join("paired.json");
        let a = device("a", Kind::Computer);
        let text = format!(r#"{{"v":2,"devices":[{{"id":"{}","kind":"computer","via":"code","extra":1}}]}}"#, a.id);
        fs::write(&path, &text).unwrap();
        let p = Paired::load(&path);
        assert!(p.unread() && p.list().is_empty() && !p.allows(&a.id.0));
        assert!(p.read_list().unwrap_err().contains("version 2"));
        assert!(p.trouble().unwrap().contains("newer version"));
        assert!(p.add(device("b", Kind::Phone)).is_err());
        assert!(p.remove(&a.id).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), text, "left exactly as it was");
        // the same file at this version reads, with fields this version does not know ignored
        fs::write(&path, text.replace(r#""v":2"#, r#""v":1"#)).unwrap();
        assert!(!p.unread());
        assert_eq!(p.read_list().unwrap().len(), 1);
        assert_eq!(ids(&p), [a.id]);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_newer_device_shape_is_left_alone_even_with_an_older_copy() {
        let d = scratch("paired-new-shape");
        let path = d.join("paired.json");
        Paired::load(&path).add(device("old", Kind::Phone)).unwrap();
        let text = r#"{"v":2,"devices":{"new":[]}}"#;
        fs::write(&path, text).unwrap();
        let p = Paired::load(&path);
        assert!(p.unread() && p.list().is_empty());
        assert!(p.add(device("new", Kind::Phone)).is_err());
        assert_eq!(fs::read_to_string(path).unwrap(), text);
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn a_wrong_shape_or_a_bad_id_is_damage_not_an_empty_list() {
        for (tag, text) in [
            ("array", "[]".to_string()),
            ("no-version", r#"{"devices":[]}"#.to_string()),
            ("bad-id", r#"{"v":1,"devices":[{"id":"zz","kind":"phone","via":"code"}]}"#.to_string()),
            (
                "bad-kind",
                format!(r#"{{"v":1,"devices":[{{"id":"{}","kind":"toaster","via":"code"}}]}}"#, "ab".repeat(32)),
            ),
        ] {
            let d = scratch(&format!("paired-{tag}"));
            let path = d.join("paired.json");
            let a = device("a", Kind::Computer);
            Paired::load(&path).add(a.clone()).unwrap();
            fs::write(&path, &text).unwrap();
            let p = Paired::load(&path);
            assert_eq!(ids(&p), [a.id], "{tag}: the copy is used");
            assert_eq!(sb_core::durable::bads(&path).len(), 1, "{tag}");
            let _ = fs::remove_dir_all(&d);
        }
    }

    #[test]
    fn random_bytes_in_the_file_never_panic() {
        let d = scratch("paired-fuzz");
        let path = d.join("paired.json");
        let mut dice = crate::testing::Dice(0x5eed_0001);
        for _ in 0..60 {
            let _ = fs::remove_file(d.join("paired.json.bak"));
            fs::write(&path, dice.bytes(200)).unwrap();
            let p = Paired::load(&path);
            assert!(p.list().is_empty());
            let _ = p.trouble();
        }
        let _ = fs::remove_dir_all(&d);
    }
}
