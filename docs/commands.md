---
description: Every command Switchboard installs, on the home computer and on each computer you add, with its synopsis, its flags and their defaults.
---

# Commands

<p class="sb-meta">Last validated: Nov 22, 2026</p>

This page lists every command that Switchboard installs, with its flags and defaults. Most people never need
them, because the app's Settings do the same things.

The home computer is the one of your computers that runs Switchboard itself. The commands and their output call
it the server. A flag that takes no value is off unless you pass it.

## On the home computer

The installer adds the `switchboard` command to `~/.local/bin` on a Mac or Linux home computer. It works the same
whichever way the home computer's software runs: as LaunchAgents on a Mac, as systemd user services on Linux, or
as plain background processes when neither is set up.

On a Windows home computer the same commands are in a PowerShell script. Run it in PowerShell as
`powershell -NoProfile -ExecutionPolicy Bypass -File "$env:LOCALAPPDATA\Switchboard\switchboard.ps1"`, followed by `start`, `stop`, `restart`, `status`,
`logs`, `setup`, `link`, `keys`, `code`, `pair`, `devices`, `forget` or `uninstall`.

| Command | What it does |
|---|---|
| `switchboard status` | Says whether each part is running: the server on port 8130, the hub on port 8132 and the downloads on port 8131. `switchboard` with nothing after it does the same. On a Windows home computer without the hub, the hub line says "not installed". |
| `switchboard start` | Starts the server, the hub and the downloads, then prints their status. |
| `switchboard stop` | Stops the three parts. Chats keep running on their own computers. |
| `switchboard restart` | Stops the three parts, starts them again and prints their status. Restart after you edit `server.json`. |
| `switchboard logs [LINES]` | Prints the last lines of each part's log. The default is 60 lines from the journal on Linux with systemd, and 20 lines from each log file otherwise. On Windows, `logs` always prints 30 lines of the server's and the downloads' logs. |
| `switchboard link` | Links the home computer to its own server, so that its chats show on the board. It sets `sb.py` up in Claude Code, installs `switchboard-node` and links it with a code from the hub on the same computer. On a computer that is linked already, it says so and changes nothing. The installer runs this on a first install, unless you pass `--no-link`. |
| `switchboard code` | Makes a code and a link that pair one computer with this home computer. Both work once, for 10 minutes. A short code needs a relay, so without one it prints a link only. |
| `switchboard pair CODE-OR-LINK` | Pairs this computer with a home computer, using a code made there, such as `K7PM-2XQ9`, or the whole link in quotes. |
| `switchboard devices` | Lists the devices paired with this home computer: each one's name, its kind, the start of its id, and how it is connected. |
| `switchboard forget NAME` | Removes a paired device. Its key stops working at once. `NAME` is the device's name as `switchboard devices` shows it, or the start of its id. |
| `switchboard home` | Moves, backs up or restores the home computer. See [switchboard-node home](#switchboard-node-home). |

`switchboard code`, `pair`, `devices`, `forget` and `home` pass what you type to `switchboard-node`, which has
the same commands. See [Pair a computer](features/pair-a-computer.md), [Get help](support.md) and
[Ports, files and settings](reference.md).

### switchboard setup

Runs first-run setup again. With no flags it asks for four things in turn: the home computer's address, your
computers, each computer's Claude folder, and the optional settings.

```sh
switchboard setup [--address ADDR] [--code [--json]] [--ssh ID=USER@HOST] [--root ID=FOLDER] [--ssh-key] [--options] [--set SETTING=on|off] [--yes]
```

- `--address ADDR`: the address your devices use for the home computer. Skips the first question. Every other
  setting in `server.json` stays as it is, so keys only stays on.
- `--code`: prints a one-time code and the lines to paste on a new computer, then stops. A code works once, for
  10 minutes. Add `--json` to print the same as JSON.
- `--ssh ID=USER@HOST`: adds a computer that is reached over ssh. Repeat it for more computers.
- `--root ID=FOLDER`: sets a computer's Claude folder. Repeat it for more computers.
- `--ssh-key`: prints the home computer's ssh public key, and makes the key the first time.
- `--options`: lists the optional settings by name, and which are on.
- `--set SETTING=on|off`: turns an optional setting on or off, then stops. Repeat it for more settings. See
  [the names](install.md#optional-settings).
- `--yes`, `-y`: takes the suggested answer everywhere and asks nothing. The optional settings stay as they are. The
  default is to ask.

Setting `NO_COLOR` or `SWITCHBOARD_PLAIN` in the environment turns colors off. See
[Install Switchboard](install.md) and [Add your computers](machines.md).

### switchboard keys

Sets how computers reach the home computer: by address, by device key, or both. A device key lets a paired
computer or phone find the home computer from any network. The command writes the `keys` setting in
`server.json` and restarts what needs it.

```sh
switchboard keys on|only|off|status [--force]
```

- `on`: computers connect with a key or by address. Needs the hub and `switchboard-node` on the home computer.
  `switchboard link` installs `switchboard-node`.
- `only`: computers connect with a key, and the ports are closed to the network. Switchboard first checks that
  this cuts nothing off, and changes nothing when it would.
- `off`: computers connect by address only. This is the default.
- `status`: prints the mode, one line for each computer, and whether the home computer is ready for `only`.
- `--force`: with `only`, switches even when something would be cut off.

`status` answers "Ready for keys only." or "Not ready for keys only yet:" with what stands in the way. Ready
means that every computer connects with its key and that nothing has connected by address for 7 days. To change
the 7, set `keys_ready_days` in `server.json`. See [Ports, files and settings](reference.md#serverjson).

Without the hub, `keys on` answers "Keys need the hub on this home computer, and it is not installed here." See
[Install Switchboard](install.md#a-windows-server).

The desktop app does the same in **Settings**, **Devices**, with **Turn keys on** and **Close the network
port**. See [Connections](concepts/connections.md#the-three-modes).

### switchboard uninstall

Removes everything Switchboard put on this computer: the helper from Claude Code, `switchboard-node`, the home
computer's software and services, and Switchboard's own Python. It asks first, then lists what it removed and
what it left. The desktop app stays installed.

```sh
switchboard uninstall [--purge] [--yes]
```

If the terminal says `command not found`, use the full path: `~/.local/bin/switchboard uninstall`.

- `--purge`: also deletes settings, history, logs and caches, this computer's device key and list of paired devices,
  and the copies Switchboard made of Claude Code's files. It asks again before it removes saved keys. The default
  is to keep all of them. Backups of the home computer always stay.
- `--yes`, `-y`: asks nothing. With `--purge`, saved keys go too.

See [Install Switchboard](install.md#uninstalling).

## Installers

The installers bring Python for Switchboard's own use, so a computer needs none of its own.

### get-server.sh

Installs the home computer's software on a Mac or Linux computer that has no copy of the repository. It downloads
the server kit, checks its SHA-256, unpacks it and runs `install-server.sh` from it.

```sh
curl -fsSL https://github.com/nicglazkov/switchboard/releases/latest/download/get-server.sh | bash -s -- --kit https://github.com/nicglazkov/switchboard/releases/latest/download/switchboard-server-kit.tar.gz
```

To pass flags to a piped script, add `-s --` after `bash`, then the flags.

- `--kit URL|FILE`: the kit to install. The default is `SWITCHBOARD_KIT_URL` when that is set, or the address
  written into the copy of `get-server.sh` you run. Pass `--kit` as shown to choose the release kit explicitly.
- `--sha256 HEX`: the SHA-256 the kit must have. The default is the `.sha256` file beside the kit, when there is
  one.
- Any other flag is passed on to `install-server.sh`.

See [Install Switchboard](install.md).

### install-server.sh

Installs or removes the home computer's software on a Mac or Linux computer, from a copy of the repository or of
the server kit. It doesn't use `sudo`.

```sh
scripts/install/install-server.sh [--no-hub] [--no-service] [--no-start] [--no-setup] [--set SETTING=on|off] [--yes] [--plain] [--uninstall]
```

- `--hub-binary PATH`: uses this `switchboard-hub`. The default is the ready-made one in the kit, or one built on
  the computer.
- `--node-dir DIR`: a folder with `switchboard-node-mac`, `switchboard-node-linux` and `switchboard-node.exe` to
  hand to computers you add.
- `--no-hub`: skips the hub. Without it there are no chat terminals and no adding a computer with a code. A hub from
  an earlier install is stopped and removed. To have one again, run the installer without this flag.
- `--no-service`: doesn't start the server when you log in. It runs as plain background processes, and services from an
  earlier install are turned off. Later updates keep it that way.
- `--service`: starts the server at login again.
- `--no-start`: installs only.
- `--no-setup`: doesn't run first-run setup at the end.
- `--no-link`: doesn't link the home computer to its own server.
- `--keys`: turns keys on after installing, and prints a code and a link for the next computer.
- `--set SETTING=on|off`: turns an optional setting on or off. Repeat it for more settings. They're all off on a new
  install, and an update leaves them as they are. It doesn't work with `--no-start` or `--standby`.
- `--standby`: installs the parts a home computer needs and starts nothing, so that the home computer can move
  here. On a computer that already had a server, that server stops and no longer starts with the computer. Run the
  installer again without the flag to bring it back.
- `--yes`, `-y`: asks nothing. Setup is skipped.
- `--plain`: prints plain lines with no colors or spinner. This is also what you get when the output is piped.
- `--uninstall`: stops and removes what the installer put in place. Your settings and history are kept, and it lists
  everything else that stays.

See [Install Switchboard](install.md#installer-options) and
[Install Switchboard, with device keys](install.md#with-device-keys).

### install-server.ps1

Installs or removes the home computer's software on a Windows PC, from a copy of the repository or of the server
kit. It needs no administrator rights.

```powershell
powershell -ExecutionPolicy Bypass -File scripts\install\install-server.ps1 [-NoStart] [-NoSetup] [-Set "SETTING=on"] [-Uninstall]
```

- `-HubBinary PATH`: uses this `switchboard-hub.exe` in place of the one in `native\dist`.
- `-NodeDir DIR`: takes the `switchboard-node` builds for the downloads from this folder first.
- `-NoHub`: skips the hub: no terminals, and computers are added over ssh. A hub from an earlier install is removed.
- `-NoLink`: doesn't link the PC to its own server.
- `-Keys`: turns keys on after installing, and prints a code for the next computer.
- `-Standby`: installs the parts a home computer needs and starts nothing, so that the home computer can move
  here. On a computer that already had a server, that server stops and no longer starts with the computer. Run the
  installer again without the flag to bring it back.
- `-NoStart`: installs only.
- `-NoSetup`: doesn't run first-run setup at the end.
- `-Set "SETTING=on"`: turns optional settings on or off, with commas between them. It works with or without the quotes.
- `-NoTasks`: registers no logon tasks and removes this install's own, so the server doesn't start when you sign in.
- `-Uninstall`: stops and removes what the installer put in place. Your settings and history are kept.

See [Install Switchboard](install.md#a-windows-server).

### pack-server-kit.sh

Makes the server kit that `get-server.sh` downloads. Run it in a copy of the repository. It writes the kit, its
`.sha256` file and a copy of `get-server.sh`.

```sh
scripts/install/pack-server-kit.sh [--base URL] [--out DIR] [--no-binaries] [--no-sources] [--no-vendor]
```

- `--base URL`: the folder the three files will be served from. The `get-server.sh` it writes then downloads
  the kit from that folder by default.
- `--out DIR`: where to write the files. The default is `dist/server-kit`.
- `--no-binaries`: leaves out the ready-made `switchboard-hub` and `switchboard-node` builds.
- `--no-sources`: leaves out the Rust sources.
- `--no-vendor`: leaves out the bundled `python-zeroconf`.

See [Install Switchboard](install.md#host-your-own-kit).

### install-agent.sh and install-agent.ps1

Installs the helper, the small program that reports a computer's chats to the home computer, on a computer that
runs Claude Code, and links that computer to your home computer. The home computer serves both scripts on port
8131, and `switchboard setup --code` prints the full line to paste.

```sh
curl -fsSL http://192.0.2.10:8131/install-agent.sh | bash -s -- --server 192.0.2.10 --code EXAMPLE-CODE
```

Replace `192.0.2.10` with your home computer's address and `EXAMPLE-CODE` with the code. On Windows, each flag has
a PowerShell form.

- `--server ADDR` (`-Server`): the home computer's address or name.
- `--code CODE` (`-Code`): the one-time code. With a code, the installer also installs `switchboard-node`.
- `--pair CODE-OR-LINK` (`-Pair`): pairs the computer by device key. Needs `--node` or `--server`, and can't be
  used with `--code`. For a standalone script without a server, supply the helper too with `--sb` or `-Sb`. See [commands from the kit](install.md#add-a-computer-with-a-code-or-a-link).
- `--relay URL` (`-Relay`): the relay to use with `--pair`.
- `--ssh-key "KEY"` (`-SshKey`): lets the home computer in over ssh with this public key, limited to the helper.
  It's refused when the path of the helper or its Python has a `$`, a `%`, a backtick or a curly quote in it. Use `--code` there.
- `--name ID` (`-Name`): the computer's id, in lowercase letters and digits. The default comes from the
  computer's own name.
- `--label NAME` (`-Label`): the name the board shows. The default is the computer's own name.
- `--sb PATH` (`-Sb`): installs this `sb.py`. The default is to download it from the home computer.
- `--node PATH` (`-Node`): installs this `switchboard-node`. The default is to download it from the home computer.
- `--update` (`-Update`): replaces a helper that is already installed. The default is to keep it.

See [Add your computers](machines.md) and [Updates](updates.md).

## On each computer: switchboard-node

`switchboard-node` is the program that links a computer to your home computer. It is installed in
`~/.local/bin`, or in `%LOCALAPPDATA%\Switchboard` on Windows. Its settings are in
`~/.config/switchboard/node.json`.

### switchboard-node pair

Links this computer by address with a one-time code and saves the link in `node.json`.

```sh
switchboard-node pair HUB CODE [--name NAME] [--label LABEL]
```

- `HUB`: the home computer's address. Port 8132 is used when you give none.
- `--name NAME`: the computer's id. The default comes from the computer's own name.
- `--label LABEL`: the name the board shows. The default is the computer's own name.

### switchboard-node pair, with a code or a link

Pairs this computer with a home computer by device key.

```sh
switchboard-node pair CODE-OR-LINK [--name NAME] [--addr IP:PORT]
```

- `--name NAME`: the name the home computer lists this computer under. The default is the computer's own name.
- `--addr IP:PORT`: an address to try for the home computer. Only a link made without a relay needs it.

### switchboard-node home

Moves the home computer to another of your computers, backs it up, or restores it.

```sh
switchboard-node home status
```

Other forms:

- `home stay`: keeps this computer as the home computer when `home status` says that another one was made home and
  can't be reached. That one steps back when it comes back.
- `home checked`: says that you've checked the list of devices after a restore. `status` and the **Devices** page
  in the app ask for that until you run it.
- `home move COMPUTER`: moves the home computer to that paired computer. Add `--retire` to have the old one
  keep no key and leave the list. The move goes on if you close the command, and `home status` says how far it
  is.
- `home move --resume [--confirm]`: finishes a move that stopped. Add `--confirm` only for an older version's
  `--retire` move after you have checked that the other computer is running as home.
- `home move --undo [--confirm]`: calls off a move that stopped, while that is still possible. Add `--confirm`
  only for an older version's move after you have checked that the other computer is not home.
- `home move --take-back`: makes the old home computer home again from its kept key if the new home computer is
  gone for good before it ever answered. Refuses while the new home computer answers.
- `home backup`: writes a backup file. The first one prints the recovery code, once. If that command was closed
  before it ended, the next backup prints the code. `--to FILE` names the
  file. The default is a new file in `home-backup` in the state folder.
- `home restore FILE`: makes this computer the home computer from a backup. It reads the recovery code from
  standard input.

See [Move or replace the home computer](features/move-or-replace-home.md).

### Other switchboard-node commands

| Command | What it does |
|---|---|
| `switchboard-node install` | Copies the program into place, sets it to run when you sign in and starts it. Pair the computer first. Installing a newer version over it doesn't end running chats. When the Linux service has a setting of your own that would end them, it isn't restarted, and the message names the file. |
| `switchboard-node run` | Keeps the link to the home computer open. This is what runs when you sign in. |
| `switchboard-node status` | Says which computer this is linked as and to which home computer, and when another program has the port the app asks it on. |
| `switchboard-node code`, `devices`, `forget NAME` | The same as `switchboard code`, `switchboard devices` and `switchboard forget`, on any computer that has `switchboard-node`. |
| `switchboard-node block NAME`, `unblock NAME` | On a paired computer, stops that computer answering one device, such as `example-laptop`, or lets it answer again. It applies to that computer only, until the home computer's list of devices changes. See [When the home computer is away](features/when-home-is-away.md#block-a-device-on-one-computer). |
| `switchboard-node relay URL` | Sets the relay this computer meets other computers through. `URL` is your relay's address, such as `https://relay.example.com`, or `none`. See [Run your own relay](features/run-your-own-relay.md). |
| `switchboard-node uninstall` | Stops the program, keeps it from starting when you sign in, and removes the program and `node.json`. Running chats keep running. It prints what it removed, and keeps this computer's device key, its list of paired devices and its log unless you add `--purge`. It names what it leaves, and that includes the helper in Claude Code. The computer stays in **Settings**, **Computers** until you remove it there. |
| `switchboard-node --version` | Prints the program's version. |

See [Add your computers](machines.md).

## On each computer: sb.py, the helper {#sbpy-the-helper}

The helper is the file `~/.claude/switchboard/sb.py`. Run it with `python3`, or with `python` on Windows. Claude
Code and the home computer run its other commands, such as `hook`, `statusline`, `rpc` and `mcp`, on their own.

### sb.py install

Adds the helper to Claude Code: its hooks and status line in `~/.claude/settings.json`, and the `switchboard` MCP
(Model Context Protocol) server in `~/.claude.json`. It makes a dated copy of the settings file first and saves
the status line you had. On Windows it also adds a logon task named `SwitchboardLaunch`.

```sh
python3 ~/.claude/switchboard/sb.py install [--dry-run]
```

- `--dry-run`: prints the change and writes nothing.

### sb.py uninstall

Takes out only what `install` added, and puts back the status line you had. If you've chosen another status line
since, that one stays. It makes a dated copy of `settings.json` and of `CLAUDE.md` before it changes them. The
`~/.claude/switchboard` folder stays, without the search index. Anything it couldn't change or delete is named, and
then it ends with 1.

If you delete that folder by hand without this, the hooks that stay in the settings do nothing, and your messages still
go through.

```sh
python3 ~/.claude/switchboard/sb.py uninstall
```

### sb.py places

Lists and changes the places on this computer, which are the folders that chats and Files may use.

```sh
python3 ~/.claude/switchboard/sb.py places [list | add PATH [--name NAME] | remove NAME | roam on|off]
```

- `list`: prints each place, its folder and its state. This is the default.
- `add PATH`: adds a folder. `--name NAME` sets its name, which defaults to the folder's own name.
- `remove NAME`: removes a place.
- `roam on|off`: turns **Allow home folder access** on or off for this computer.

See [Places and folders](concepts/places-and-folders.md).

### sb.py secret

Saves, removes and lists the keys that a library tool needs, in this computer's keychain.

```sh
python3 ~/.claude/switchboard/sb.py secret set TOOL NAME
```

- `set TOOL NAME`: asks for the value and saves it. What you type is hidden.
- `rm TOOL NAME`: removes the key.
- `list [TOOL]`: prints which keys are set and which are missing, never their values. The default is every tool.

Replace `TOOL` with the tool's name and `NAME` with the key's name. See [Library](features/library.md).

## The desktop installer {#the-desktop-installer}

**Install Switchboard** on the Mac disk image and `Switchboard-Setup-<version>.exe` on Windows are the same
program. Opened normally, it shows a window. From a script, it takes flags.

```sh
Switchboard-Setup-0.8.23.exe --quiet [--open-at-login] [--desktop-shortcut] [--open]
```

Replace `0.8.23` with the version you downloaded.

- `--quiet`, `-q`: installs with no window and prints one line for each step.
- `--uninstall`: uninstalls. With `--remove-data`, it also removes the app's settings, and `switchboard-node`
  when this computer has one.
- `--app PATH`: the app to install. The default is the one the installer carries.
- `--dest DIR`: where to install. The default is Applications on a Mac and `%LOCALAPPDATA%\Programs` on Windows.
- `--open-at-login`: opens Switchboard when you sign in.
- `--add-to-dock`: adds Switchboard to the Dock on a Mac.
- `--desktop-shortcut`: adds a desktop shortcut on Windows.
- `--open`: opens Switchboard when the install is done.
- `--force-quit`: stops a running copy that doesn't quit when asked.
- `--eject`: ejects the disk image when done, on a Mac.
- `--help`, `-h`: prints the flags.

With `--quiet`, the exit code says what happened:

| Exit code | Meaning |
|---|---|
| `0` | Done |
| `1` | Failed |
| `2` | Wrong flags |
| `3` | Refused, because a newer version is already installed |

See [The apps](apps.md).
