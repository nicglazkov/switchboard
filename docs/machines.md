---
description: How to add each computer where you use Claude Code to your home computer, with a one-time code or over ssh, and how to rename, remove and check a computer.
---

# Add your computers

<p class="sb-meta">Last validated: Nov 22, 2026</p>

This page is for adding the computers where you use Claude Code, so that their chats show on the board, the
app's main view of every chat. Adding a computer puts the helper on it and links it to your home computer, the
one of your computers that runs Switchboard itself.

The helper is two small programs: `sb.py`, which reports each chat from inside Claude Code, and
`switchboard-node`, which keeps a link open to the home computer.

## Two ways to add a computer

<figure class="sb-fig" markdown="0">
--8<-- "docs/diagrams/add-computer.svg"
<figcaption>Figure 1. A computer added with a code connects out to the home computer. A computer added over ssh
is reached the other way.</figcaption>
</figure>

| | With a code | Over ssh |
|---|---|---|
| What you do | Paste one line on the computer | Paste one line on the computer, then type its ssh address in setup |
| The computer needs | Nothing more | An ssh server running |
| Who connects | The computer connects out, so it can be behind another router | The home computer logs in to the computer |
| The home computer needs | The hub, the part that carries the links. A Mac or Linux home computer has it | Nothing more |

Use a code unless your home computer has no hub. A Windows home computer has one only when it was installed
from a copy that carries it. See [Install Switchboard](install.md#a-windows-server).

Both ways run the helper with Switchboard's own Python, downloaded from the home computer. A computer where that
build doesn't run needs Python 3.9 or newer.

## Add a computer with a code

### Prerequisites

- A home computer with the hub, running. See [Install Switchboard](install.md).
- Claude Code on the computer you are adding. If it isn't there, the installer warns you and carries on.

### Get a code

Get a code in any of these places:

- In the app, open **Settings**, select **Computers**, then **Add a computer**. The command palette and Files
  have **Add a computer** too.
- On the home computer, run `switchboard setup` and choose **Add a computer with a code**.
- On the home computer, to skip setup's other questions, run this command.

```sh
switchboard setup --code
```

Each of them shows a code and one line for each system. A code works once, for 10 minutes.

### Paste the line on the computer

Open a terminal on the computer you are adding, pick the line for its system, and paste it.

=== "macOS"

    ```sh
    curl -fsSL http://192.0.2.10:8131/install-agent.sh | bash -s -- --server 192.0.2.10 --code ABC234
    ```

=== "Linux"

    ```sh
    curl -fsSL http://192.0.2.10:8131/install-agent.sh | bash -s -- --server 192.0.2.10 --code ABC234
    ```

    On a Linux computer without `curl`, setup shows a second line that downloads with Python.

=== "Windows"

    In PowerShell:

    ```powershell
    & ([scriptblock]::Create((iwr -UseBasicParsing http://192.0.2.10:8131/install-agent.ps1).Content)) -Server 192.0.2.10 -Code ABC234
    ```

Copy the line you were shown, not this one. Yours has your home computer's address in place of `192.0.2.10` and
your code in place of `ABC234`.

The line runs the helper's installer, which does four things:

1. Finds a Python to run the helper with: Switchboard's own, or the computer's Python 3.9 or newer.
2. Downloads `sb.py` and `switchboard-node` from your home computer, on port 8131, and checks each against the
   home computer's list of SHA-256 sums.
3. Sets `sb.py` up in Claude Code's settings. A helper that is already there is kept, unless you add `--update` on Mac or Linux, or `-Update` in PowerShell.
4. Links the computer and sets `switchboard-node` to start when you log in: a LaunchAgent on a Mac, a systemd
   user service on Linux, a logon task on Windows. None of them needs an administrator.

The computer shows on the board within a minute.

The line the app shows is shorter. It downloads `switchboard-node` from your home computer, or from the newest
release on GitHub when the home computer has none for that system, and fetches `sb.py` only when the computer
has none.

!!! note ""
    To read the installer before you run it, download `http://192.0.2.10:8131/install-agent.sh`, or
    `install-agent.ps1` for Windows, and run the file yourself. See
    [Commands](commands.md#install-agentsh-and-install-agentps1).

### Pick its start folder {#pick-its-claude-folder}

Each computer has a start folder (called the Claude folder in older versions), where new chats and the folder picker
start. Setup asks for it once the computer is linked. In the app, open **Settings**, select **Computers**, open the
computer, and use **Choose** or **Type a path**.

See [Places and folders](concepts/places-and-folders.md).

### The home computer itself

The installer adds the home computer to its own board on the first install. To add it later, run
`switchboard link` there, or paste the line there as you would on any other computer.

### When the address changes

A computer added with a code keeps the one address from the line you pasted. If your home computer's address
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

## Add a computer with device keys

!!! note ""
    The server installer turns on device keys after a fresh home computer links itself. Updates keep your choice.

A device key is a key that each computer or phone makes for itself. With device keys, a computer joins by a
short code or a link, not by an address, and then finds the home computer from any network.

1. On the home computer, turn keys on once:

    ```sh
    switchboard keys on
    ```

2. Make a code:

    ```sh
    switchboard code
    ```

3. On a computer that already has the helper, enter the code:

    ```sh
    switchboard-node pair K7PM-2XQ9
    ```

    Replace `K7PM-2XQ9` with your code, or with the whole link in quotes.

The desktop app has the same steps in **Settings**, **Devices**, with **Turn keys on** and **Add a device**. A
new computer gets the helper and joins in one step with the installer's `--pair` flag. See
[Pair a computer](features/pair-a-computer.md),
[Pair a phone](features/pair-a-phone.md) and [Install Switchboard](install.md#with-device-keys).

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
want it. A computer added with a code also has `switchboard-node`. Remove it with:

```sh
switchboard-node uninstall
```

This stops it and removes its login item, the program and its settings, then prints what it removed.

`switchboard uninstall` does both at once. See [Install Switchboard](install.md#uninstalling).

## Ask the helper how it is connected

On a computer added with a code, run:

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

- A computer added with a code keeps the address it was added with.
- A Windows home computer without the hub adds computers over ssh only.
- A Windows computer's helper is a logon task, so after a restart it comes back when someone signs in to
  Windows.

## Troubleshooting

For a computer that doesn't show up, goes offline or stops connecting, see
[Troubleshooting](troubleshooting.md#computers).
