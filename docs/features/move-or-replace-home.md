---
description: How to move the home computer to another of your computers without pairing anything again, back it up behind a recovery code, and restore it on a new computer.
---

# Move or replace the home computer

<p class="sb-meta">Last validated: Nov 24, 2026</p>

!!! note ""
    This is command line only and needs device keys turned on.

The home computer is the one of your computers that runs Switchboard itself. This page is for moving that job to
another of your computers, for example a new desktop that is on all day, and for bringing it back from a backup
when the old home computer is gone. Your other computers and phones follow, and you don't pair anything again.

## How it works

Every device is paired with the home computer's device key, not with its address or its name. The home computer
is whichever computer holds that key and the home computer's files, so moving both moves the home computer.

A move has a fixed order. The home computer checks the other computer, stops its own server, packs its files and
sends them. It then gives itself a new device key and stops answering as home. Only after that does it send the
home computer's key, and the other computer takes over. The old home computer stops answering before the other
one starts, so a move that is cut short leaves you with no home computer, never two, and one command finishes
it. In a test between a Mac and a Windows PC, nobody answered as the home computer for about 3 seconds.

The old home computer keeps a copy of the home computer's key until the new one has answered as home, and wipes it
then. It stays paired as one of your computers, under its new key. With `--retire` it waits for that answer, then
keeps no key and leaves the list.

A backup is one file, sealed with a key made from a recovery code. A restore opens the file with that code on
another computer, which then answers as the home computer.

## Move the home computer

### Prerequisites

- Keys turned on. See [Pair a computer](pair-a-computer.md#turn-keys-on).
- The other computer paired, connected and on the same release.
- A [backup](#back-up-the-home-computer) made just before the move. If the other computer breaks right after it, the
  backup is the way back.

### Prepare the other computer

The other computer needs the parts a home computer runs. On a Mac or Linux computer, run the installer with
`--standby`:

```text
install-server.sh --standby
```

On Windows:

```text
install-server.ps1 -Standby
```

If that computer was a home computer before, a standby install also stops its server and keeps it from starting
with the computer.

A standby install starts nothing. It ends with "Installed as a standby: nothing runs. This computer can take
over as the home computer."

### Check that the move is possible

On either computer:

```text
switchboard-node home status
```

On the other computer, the answer includes "It has the parts a home computer needs, so the home computer can
move here."

### Move

On the home computer:

```text
switchboard-node home move example-desktop
```

Replace `example-desktop` with the other computer's name as `switchboard-node devices` shows it.

Switchboard says "Moving the home computer. The server here stops now, and nobody answers as home until the
other computer has taken over." When it ends, it says "The home computer is now example-desktop." and how long
nobody answered.

To have the old home computer leave your computers altogether, add `--retire`:

```text
switchboard-node home move example-desktop --retire
```

A standby install doesn't start Switchboard when the computer starts. After a move to one, run the installer
once more on the new home computer without `--standby`. The move says so when it ends, and so does a restore.

The move runs in Switchboard's helper, and the command only shows it. You can close the terminal or lose the
connection, and the move goes on. `switchboard-node home status` says how far it is. The same command again shows
the move that is running.

If something fails before the other computer has been given the home computer's key, the move is called off and the
server here starts again.

### Finish or call off a move that stopped

If the helper itself stops during a move, for example in a power cut, it goes on when it starts again. It calls the
move off if nothing had been handed over, and finishes it otherwise. If the other computer can't be reached then,
this computer becomes the home computer again, unless the key was already on its way. In that case it keeps asking
the other computer.

`switchboard-node home status` says "A move to example-desktop was started and isn't finished" while a move waits.
To finish it now:

```text
switchboard-node home move --resume
```

To call it off:

```text
switchboard-node home move --undo
```

You can call a move off until the other computer has taken over. The two computers write down what became of the
move, so a call-off counts on both, or not at all. If Switchboard can't tell whether it has, it
refuses, and you need to use `--resume` instead.

The move is done once the other computer has answered as the home computer, with the files on its disk. Until then
this computer keeps asking, and neither of the two pairs a new device. If the other one can't be told that the old home
computer stepped back because that one is gone, remove it from your devices there.

### The other computer broke during or right after a move

If it is broken for good before it ever answered as home and the old home computer still holds the kept key
(`device.key.kept`), you can make the old home computer home again without a backup:

```text
switchboard-node home move --take-back
```

Switchboard checks that the new home computer isn't answering, warns you that the other computer must never run as
the home computer again, and asks you to type `yes` before putting the key back.

If the old home computer no longer has the kept key (or was retired), bring the home computer back from a backup, on
this computer or another one with the parts:

```text
switchboard-node home restore home.sbk
```

That ends the move. If the other computer works again after all, it steps back when it reaches this one, and pairs
nobody before it has looked for it.

### A half-done move left by an older version

If a move started by an older version stopped while the key was on its way (it has no move id), Switchboard can't
always verify automatically which computer is home. First check the other computer, then:

- If the other computer is running as home and this one was started with `--retire`, finish retiring this computer:
  `switchboard-node home move --resume --confirm`
- If the other computer is not home (and cannot be reached as home), call the move off here:
  `switchboard-node home move --undo --confirm`

Both commands refuse if the other computer can be reached in the opposite state, so they never leave two home
computers running while both can be reached.

## Back up the home computer

On the home computer:

```text
switchboard-node home backup
```

The first backup prints a recovery code, 26 characters in groups of five:

```text
Recovery code: XXXXX-XXXXX-XXXXX-XXXXX-XXXXX-X
Write it down now. It is shown this once and is kept nowhere on this computer.
```

Later backups use the same code and don't print it again. To choose where the file goes, add `--to` and a path:

```text
switchboard-node home backup --to /Volumes/example-disk/home.sbk
```

Without `--to`, the file goes into the folder `home-backup` in the home computer's state folder. Copy it to
another computer or disk. A backup that stays on the home computer is lost with it.

!!! note ""
    A backup file and its recovery code together are your home computer. Anybody who has both can become it.
    Keep them apart: the file on another disk, the code on paper.

## Restore the home computer

Restore on a computer that has the home computer's parts (a standby install, as above) and isn't a home
computer already.

If you only want to try a backup out, do it on a computer that can't reach your home computer. Your home computer
stops when it reaches a restored one.

```text
switchboard-node home restore home.sbk
```

Replace `home.sbk` with the path of the backup file. Type the recovery code when asked. The terminal shows the
code as you type it.

When it ends, the computer is the home computer as it was when the backup was made:

- Chats, settings and devices paired since the backup are lost. Pair those devices again.
- A device you removed after the backup is removed again as soon as another of your computers connects that knows of
  the removal. The old home computer tells it too, if it's still there and steps back because of the restore.

Check the list of devices after a restore with `switchboard-node devices`, and remove what doesn't belong there. The
home computer can only learn of a removal from a computer or phone that knows of it, and it doesn't take over one
made on another restored home computer, for example in a trial. `switchboard-node status` on the home computer and the
**Devices** page in the Mac, Windows and Linux app ask you to check until you've run this on the home computer:

```text
switchboard-node home checked
```

You can restore the same backup in the same place more than once. The home computer keeps what it learned about
removals the first time and uses it again.

**Never start the old home computer after a restore**, and never restore one backup on two computers. If two
computers do answer as the home computer, the one you restored last stays, also when the other one took over in a
move the backup knows nothing of. The other one steps back once it reaches it, and says "This computer was the home
computer until it moved. It isn't answering as home." Work done on the one that steps back isn't merged. It's kept on
that computer, in `~/.local/share/switchboard`.

### If the restore was only a trial

Turn Switchboard off on the computer you tried it on. Your other computers may already have heard of that home
computer and tell your real one about it. The real one doesn't stop for that. It goes on as the home computer, adds no
devices for now, and `switchboard-node home status` there says that another computer was made home and can't be
reached. Until that's settled, your other computers may still let in a device you remove on the home computer. To
settle it, connect to the computer that should stay home. Open **Settings > Devices** on desktop or
**Settings > Home computer** on iPhone or a paired Android phone. Choose **This one stays home** and confirm. If the two claims
have changed, check the list again. If the button is missing on an older installation, run this on the
computer that should stay home:

```text
switchboard-node home stay
```

Your devices follow it again as soon as they reach it, and the computer from the trial steps back if the two ever reach
each other. A device that can reach both but is connected to the trial stays there for now and tells it: then
`switchboard-node home status` on that computer says that another one was made home. If your real home
computer has already stepped back, because the two reached each other, restore a backup there.

## After a move

The old home computer's key is overwritten once the new one has answered as home, but copies of its disk made before the move still hold it. That
includes Time Machine, File History, disk images, cloud sync of the home folder and a cloned disk. Delete the
folder `~/.config/switchboard` from those copies (on Windows, `%USERPROFILE%\.config\switchboard`), or keep them
as safe as the home computer itself.

Before you sell, give away or throw out a disk that held the home computer's key, wipe it, unless it was
encrypted all along with FileVault, BitLocker or LUKS. `--retire` alone isn't enough.

A move doesn't help if somebody else may have copied the key, because the key that moves is the same key. Set up
a new home computer and pair every device again.

## If a clock is wrong

The home computer dates its list of devices, and the others don't take a list dated more than ten minutes ahead of
their own clock.

- If the home computer's clock was ahead, set it right. The next change to the list goes out with the right date. If
  nothing changes, the list goes out again ten minutes later. Until then the others keep the list they have, but they
  stop answering a device you removed as soon as they hear of the newer one.
- If another computer's clock is behind, the same happens there until that clock is right.
- If the home computer's clock is behind, changes still reach the others. If it's more than seven days behind, they
  answer no device until it's right.

## Limitations

- The apps have no screens for this, and there are no scheduled backups.
- A backup made before a move must not be restored while the newer home computer still runs. Stop the newer one for
  good first. It steps back only once the two can reach each other. Until then both answer.
- An old home computer that's started again learns of the new one only from the new one itself or from a device that
  has been on both. If neither can reach it, both go on and neither says so, and a device stays with the one it finds.
- A computer that was off for more than seven days says so in `switchboard-node status`, and answers no device until it
  has reached the home computer. If it's on that one's list, it connects by itself. If its status says that the home
  computer no longer lists it, or can't be reached although it's on, pair it again with a new link from the home
  computer.
- If you restore on two computers that know nothing of each other, the one whose clock says the later time stays. If
  a clock is wrong, that can be the wrong one. Restore again on the computer that stepped back, and it stays.
- A computer on version 0.9.32 or older hears of a removal made while the home computer's clock was ahead only once
  that clock is right.
- A home computer on version 0.9.22 or older doesn't always step back at once. It does when it hears of a list with a
  higher number, which the restored one makes as soon as it has seen the other's list.
- An old home computer that starts from an old copy answers as home until it reaches the new one. Until then, a
  device that reaches only that computer sees old chats.
- After a move, the old home computer's chat history, library and settings stay on its disk. Only the keys are
  wiped.
- A computer that took no part in the move keeps showing the home computer under its old name.
- There is no way back to the old home computer without a backup once the other one was given the key.
- A Windows computer can take over or be restored to. A Windows home computer is installed by hand.

## Troubleshooting

### A move started by an older version doesn't finish

`--resume` finishes it if the other computer answers as the home computer. A move with `--retire` can't be checked that
way. If the other computer works as the home computer, stop Switchboard here, delete `home-move.json` from
`~/.config/switchboard`, and start it again. To use this computer again, pair it like a new one.

### It does not have the parts a home computer needs

Run the installer with `--standby` on that computer, then try again.

### Only this computer's home computer may ask that

The command was run on a computer that isn't the home computer. Run `switchboard-node home move` on the home
computer itself.

### The backup doesn't open

Switchboard can't tell a wrong recovery code from a damaged file, so the message names both. Check the code first,
one group at a time. A restore that fails changes nothing.

## Check a move before relying on it

Use disposable homes and sample chats. Keep a local record of the date, platform, app and helper versions, elapsed time and outcome for each step. Leave names, addresses and codes out of shared results.

1. Pair a phone before moving. Keep a chat open on each computer. Move home, reconnect without pairing again and compare the displayed home name with the new name. Check that both chats still open. Move back and repeat. A saved name can be out of date.
2. Restore a backup to a clean installation. Time from starting the restore to opening a chat from the old board. Keep the previous host offline while its replacement runs.
3. Switch between two distinct homes on the same phone, including two with the same display name. Check chats, drafts and pending messages stay on their own board.
4. With a terminal open on each phone platform and desktop, make home unreachable and bring it back. Check the connection notice and verify that no uncertain send repeats. Block a test device, confirm it loses access, then unblock it and check access again.
