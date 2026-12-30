---
description: Add a second computer so you can start chats there from your board.
---

# Add a second computer

Keep both computers awake on the same trusted network. One home computer is enough.

1. On the second computer, [install the same Switchboard release](apps.md) for Mac or Windows. Open it and stay on **Connect to your home computer**.
2. On the home computer, open **Settings > Devices > Add a device**. Click **Copy link**. Transfer the link privately, for example in a note you can open on both computers.
3. On the second computer, paste the link and click **Connect**. If both computers use the same relay and you see **Copy code**, you can enter that short code instead.
4. If the app asks for **Home computer's address**, find **This computer's address** in the invitation and click **Copy address**. Paste it on the second computer and click **Connect** again.
5. When the board opens, check **Settings > Computers** for the new computer. Choose its start folder when asked. To run chats there, select it and click **Install & sign in** for Claude Code or Codex. Pick that computer in **New chat**.

**Connect** installs the chat helper and sets it to reconnect when you sign in. The invitation works once for ten minutes. If it expires, open **Add a device** again.

If you see **Turn on device keys**, [turn them on](features/pair-a-computer.md#turn-keys-on) to use an invitation. If you keep them off, use [the command below](#add-a-computer-with-a-code).

### Pick its start folder {#pick-its-claude-folder}

Each computer has a start folder (called the Claude folder in older versions), where new chats and the folder picker
start. Setup asks for it once the computer is linked. In the app, open **Settings**, select **Computers**, open the
computer, and use **Choose** or **Type a path**.

See [Places and folders](concepts/places-and-folders.md).

## Other ways {#two-ways-to-add-a-computer}

### Use a command with device keys off {#add-a-computer-with-a-code}

Use this only if the home computer has device keys off and the hub and downloads are running.
The command uses a different code from a device invitation.

1. On the home computer, open **Settings > Computers > Add a computer**. Click **Get a code**.
2. Select the new computer's operating system and click **Copy command**. Transfer the whole line privately. It works once for ten minutes.
3. On the new Mac, press Command + Space, type **Terminal** and press Return. On Windows, open Start, type **PowerShell** and open **Windows PowerShell**.
4. Paste the line and press Enter. When the computer appears on the board, click **Choose start folder**.

### When the address changes

A computer added with the command keeps the one address from the line you pasted. If your home computer's address
changes, or the computer moves to a network where that address doesn't lead home, add it again with a new code.
For a laptop that leaves home, use an address that works everywhere. See
[Install Switchboard](install.md#away-from-home).

## Add a computer over ssh {#over-ssh}

The home computer needs the OpenSSH client, including `ssh-keygen` and `ssh-keyscan`. With SSH (remote login), it logs in to the computer with a key that can run the helper and nothing else.

### Prerequisites

The computer needs an ssh server running:

- On macOS, open System Settings, select **General**, then **Sharing**, and turn on **Remote Login**.
- On Linux, install `openssh-server`.
- On Windows, turn on the OpenSSH Server feature.

### Add it in setup

1. On the home computer, run `switchboard setup` and choose **Add a computer over ssh**.
2. Paste the line setup shows on the computer you are adding. It installs the helper and adds the home
   computer's key to the computer's `authorized_keys`.
3. Back in setup, type the computer's ssh address, such as `me@example-mac.local`.

The key is `~/.ssh/switchboard_ed25519.pub` on the home computer. The line adds it with a `command=` that runs
the helper only, with no shell and no port forwarding. For an administrator account, Windows reads keys from
`%ProgramData%\ssh\administrators_authorized_keys`, so the installer puts the key there.

To do the same from a script, with no questions:

```sh
switchboard setup --ssh example-mac=me@example-mac.local --root example-mac=~/Code
```

Replace `example-mac` with a name for the computer, `me@example-mac.local` with its ssh address, and `~/Code`
with its Claude folder.

## What the board shows for a computer

Each computer is one row on the board. The label at the left of its row shows its name, its system and chat
count (for example "macOS, 4 chats"), how much memory Claude is using there, the tools the computer reports, and
**New terminal**, which starts a new chat there.

A computer that can't be reached says **Offline**, and its chats come back when it does. A computer that hasn't
reported for 45 seconds shows its chats in gray, with a note such as "As of 2m ago".

See [The board](board.md#a-computers-row).

## Rename a computer

1. Open **Settings** and select **Computers**.
2. Open the computer.
3. Select **Rename** and type the new name.

The board shows the new name at once. The computer's **Id** never changes, so its chats and history stay with
it.

## Remove a computer {#remove-a-computer}

Removing a computer takes two steps, one in the app and one on the computer. The app can't take the helper off
a computer for you.

### Remove it from the board

1. Open **Settings** and select **Computers**.
2. Open the computer.
3. Select **Remove this computer**, and select it again to confirm.

Switchboard stops watching the computer. Its chats and files stay on it. A computer that only lost its link is
not removed: it stays in the list, offline, with its settings, until you remove it or add it again.

### Remove the helper from the computer

On the computer, take `sb.py` out of Claude Code's settings:

```sh
python3 ~/.claude/switchboard/sb.py uninstall
```

This removes only what the helper added. The folder `~/.claude/switchboard` stays, so delete it if you don't
want it. A computer with the chat helper also has `switchboard-node`. Remove it with:

```sh
switchboard-node uninstall
```

This stops it and removes its login item, the program and its settings, then prints what it removed.

`switchboard uninstall` does both at once. See [Install Switchboard](install.md#uninstalling).

## Ask the helper how it is connected

On a computer with the helper installed, run:

```sh
switchboard-node status
```

It answers with the name the computer has on the board and the home computer it is linked to:

```text
Linked as example-mac to the hub at 192.0.2.10:8132.
sb.py: /Users/you/.claude/switchboard/sb.py  python: python3
```

A computer that was never linked says so, and tells you to get a code.

The same command also says whether keys are on, which home computer this one is paired with, whether the
connection is direct or through a relay, and one line that starts with `Problem:` for each thing that is wrong.
See [Pair a computer](features/pair-a-computer.md#troubleshooting).

## Limitations

- A computer added with the command keeps the address it was added with.
- A Windows home computer without the hub adds computers over ssh only.
- A Windows computer's helper is a logon task, so after a restart it comes back when someone signs in to
  Windows.

## Troubleshooting

For a computer that doesn't show up, goes offline or stops connecting, see
[Troubleshooting](troubleshooting.md#computers).
