---
description: Switchboard's ports, where every file lives on each system, the keys of server.json, and the environment variables you can set.
---

# Ports, files and settings

<p class="sb-meta">Last validated: Nov 22, 2026</p>

This page lists the ports Switchboard uses, the files it keeps on each computer, and the environment variables
that change how it runs. It is for anyone who sets up a firewall, makes backups or runs Switchboard in an unusual
place. File names and commands say server for the home computer, the one of your computers that runs Switchboard
itself.

## Ports

Three ports on the home computer answer your network. None of them has a password. See
[Privacy and security](privacy.md#no-passwords-on-purpose).

| Port | What it carries |
|---|---|
| `8130` | The server's API, which the apps use |
| `8131` | The downloads for adding a computer: `install-agent.sh`, `install-agent.ps1`, `node/sb.py`, the `switchboard-node` builds and `node/SHA256SUMS` |
| `8132` | The hub: chat terminals, and the links from your computers |

Two more ports answer only the computer they are on.

| Port | Where | What it carries |
|---|---|---|
| `8136` | The home computer, while keys are on | The hub's listener for paired computers. `switchboard-node` hands it the terminal and link connections that arrive through the tunnel |
| `8137` | Every computer where `switchboard-node` runs | The control API of `switchboard-node`: status, making a code, pairing, listing and removing devices, and setting the relay |

On a paired computer that is not the home computer, `switchboard-node` also listens on that computer's own
`127.0.0.1:8130` and `127.0.0.1:8132`, and carries what connects there to the home computer.

## On the home computer

| What | Where |
|---|---|
| Settings | `~/.config/switchboard/` |
| History and state | `~/.local/share/switchboard/` |
| The server's program | `~/.local/share/switchboard/app/` |
| What new computers download | `~/.local/share/switchboard/downloads/` |
| The `switchboard` command | `~/.local/bin/switchboard` |
| The hub | `~/.local/bin/switchboard-hub` |
| The install log | `~/.local/share/switchboard/logs/install.log` |
| The update log | `~/.local/share/switchboard/update/update.log` |

On a Windows home computer, the settings are in `%USERPROFILE%\.config\switchboard\`, the history and state in
`%USERPROFILE%\.local\share\switchboard\`, and the program, the downloads, the logs and `switchboard.ps1` in
`%LOCALAPPDATA%\Switchboard\`. The hub, when it is installed, is
`%LOCALAPPDATA%\Switchboard\switchboard-hub.exe`.

### Settings files

These files are in `~/.config/switchboard/`.

| File | What it holds |
|---|---|
| `server.json` | Where the server listens and who it answers |
| `ports.json` | The ports of the server, the downloads and the hub, when they aren't the usual ones |
| `fleet.json` | Your computers |
| `setup.json` | What first-run setup has done |
| `budget.json` | Your daily budget |
| `downloads.json` | Your own download page for updates, when you set one |
| `apns.json` and `apns/` | The key for iPhone notifications, when you set one |
| `term.key` | The key the server and the hub share for terminals |
| `device.key` | This computer's device key, with `keys.lock` and `keys-next.lock` beside it |
| `node-port.json` | The UDP port this computer listens on for your other devices, with device keys. It has nothing to do with `ports.json` |
| `blocked.json` | The devices blocked on this computer, with device keys |
| `backup.key` | The key that seals backups of the home computer, made from the recovery code, with device keys |
| `home-move.json`, `home-stepdown.json` | A move of the home computer that is under way, and the note that this computer was the home computer and has stopped answering as it, with device keys |

### State files

These files are in `~/.local/share/switchboard/`. The app's Settings write `prefs.json`, so you don't need to edit
it by hand.

| File | What it holds |
|---|---|
| `prefs.json` | The choices you make in the app's Settings that belong to the home computer |
| `model_notes.json` | The newest notes on what each model is good and bad at, and when the server last looked for them |
| `names.json`, `keep.json`, `tabs.json` | The names you gave chats, the chats you keep, and the tabs each app has open |
| `machines.json`, `nodes.json` | The list of computers the server writes for the hub, and the computers linked with a code |
| `devices.json`, `widget_tokens.json` | The phones to notify, and which paired device each one is |
| `alerts.json` | Which questions you were alerted about, and the alerts still open |
| `removed_phones.json` | Phones you removed, so they can't sign up for notifications again until you pair them |
| `budget_state.json`, `spend.json`, `week_history.json` | Usage and budget history |
| `jobs.json` | Chats sent by Claude |
| `known.json` | What each computer could do when it last answered, and its accounts, so work can wait for one that's off |
| `update/state.json` | The last update of the home computer |
| `env` | Environment variables the installer set, such as `SWITCHBOARD_TZ` |
| `paired.json` | The devices paired with this computer, and the home computer it is paired with |
| `python/` | Switchboard's own Python |
| `home-backup/` | Backups of the home computer, as `.sbk` files, with device keys |

### Services and logs

| System | Runs as | Logs |
|---|---|---|
| macOS | LaunchAgents `com.switchboard.server`, `com.switchboard.hub` and `com.switchboard.downloads` | `~/Library/Logs/Switchboard/` |
| Linux with systemd | User units `switchboard`, `switchboard-hub` and `switchboard-downloads` | `journalctl --user -u switchboard -u switchboard-hub -u switchboard-downloads` |
| Linux without systemd | Background processes, with their process ids in `~/.local/share/switchboard/run/` | `~/.local/share/switchboard/logs/` |
| Windows | Logon tasks `SwitchboardServer` and `SwitchboardDownloads`, and `SwitchboardHub` when the hub is installed | `%LOCALAPPDATA%\Switchboard\logs\` |

`switchboard logs` prints the last lines on every system. See [Commands](commands.md).

Where the logs are files, each one stops at about 4 MB. It then becomes `server.log.1`, and the three newest old ones
are kept. On Linux with systemd the journal has its own limit. A line that comes again and again is written once, then
`(the same again, 12 more times)`.

### server.json {#serverjson}

`server.json` sets where the server listens and who it answers. The server writes the file on its first start and
reads it only when it starts, so run `switchboard restart` after you change it.

| Key | What it does | Default |
|---|---|---|
| `bind` | The addresses the server listens on, IPv4 or IPv6. `0.0.0.0` is every IPv4 address of the computer, and `::` every IPv6 one. | `["0.0.0.0"]` |
| `hosts` | The names and addresses that are the server's own. The server refuses a request for any other name. | Found at first start |
| `origins` | The server's addresses as the apps and the hub are told them, such as `http://192.0.2.10:8130`. | Found at first start |
| `allow` | The kinds of name the server also accepts: `private` for an address on a home network or Tailscale, `local` for a name that ends in `.local`, and `tailscale` for a name that ends in `.ts.net`. An empty list turns all three off. | All three |
| `keys` | How computers reach the home computer: `off` by address, `both` by address or by device key, `only` by device key with the ports closed to the network. A value the server doesn't know counts as `only`. Set it with `switchboard keys`. | `off` |
| `keys_ready_days` | How many days with no connection by address the home computer waits for before it calls `only` safe. A whole number from 1 to 90. Read without a restart. | `7` |
| `peers` | More addresses the server answers, each one an address or a network such as `203.0.113.0/24`. `["any"]` answers every address. | None |

The server always answers its own computer, private home and office networks, link-local addresses and Tailscale
addresses. A request from any other address is refused unless `peers` lists it, and the server's log names the
address it refused. If a proxy passes a request on, the address in the proxy's headers is checked too, wherever the
proxy runs.

An entry the server can't use is left out, and the log names it. If `bind` has no address the server can use, the
server doesn't start, because it could end up open to more than you meant.

The server announces itself on the home network, so the apps there find it. It doesn't when `bind` has only
`127.0.0.1` and `origins` names no other address. If `origins` does name one, the server is still announced, because a
proxy or Tailscale may pass that address on to it. So if you change `bind` to `127.0.0.1` and nothing passes requests
on, take the network addresses out of `origins` too.

!!! note ""
    With `"peers": ["any"]`, anyone who can reach port 8130 can see and run your chats, because Switchboard has
    no passwords. See [Privacy and security](privacy.md#no-passwords-on-purpose).

### Copies of its files {#copies-of-its-files}

The server keeps a copy of each settings and state file beside it, named `<name>.bak`. The copy is the file as it
was before the last change.

A file that can't be read, for example after a power cut, a full disk or a wrong edit, is never thrown away. The
server renames it `<name>.bad-<date>-<time>`, keeps the newest three of those, uses the `.bak` copy in its place and
says so in its log. A file that is there but won't open is tried again, and if it still won't open, the server
uses the `.bak` copy and leaves the file as it is. Until it opens again, nothing is saved to it, and a
change you make in an app says so.

When there is no good copy either, the server falls back to the safest choice:

| File | Until you fix it |
|---|---|
| `server.json` | The server answers its own computer only. Put a good file back, or delete the file and its `.bad` copies to start from the defaults, then restart. |
| `fleet.json` | Each of your computers is kept to its start folder, and **Allow home folder access** is off. If the file is only locked, each keeps the setting it has. |
| `prefs.json` | Settings are at their defaults, the ones you turn on yourself are off, and Switchboard doesn't put chats to sleep. |
| `library.json` | The Library is empty, and the tools on your computers stay there. |
| `keep.json`, `tabs.json` | Switchboard doesn't put chats to sleep. |
| `term.key` | The server makes a new key. Restart the home computer's software if terminals don't open. |

The helper, the small program on each computer that reports its chats, treats its own files in
`~/.claude/switchboard/` the same way and says so in `sb.log`. See [Troubleshooting](troubleshooting.md).

## On each computer

| What | Where |
|---|---|
| The helper | `~/.claude/switchboard/sb.py` |
| The helper's log | `~/.claude/switchboard/sb.log`, which starts again past 5 MB and keeps the old one as `sb.log.1` |
| Fresh starts, holds and stops | `~/.claude/switchboard/state/events.json`, which keeps the newest 2,000 with sizes and ids, never chat text |
| Places | `~/.claude/switchboard/agent.json` |
| The link to the home computer | `~/.config/switchboard/node.json` |
| The device key | `~/.config/switchboard/device.key` |
| Paired devices | `~/.local/share/switchboard/paired.json` |
| `switchboard-node` | `~/.local/bin/switchboard-node`, or `%LOCALAPPDATA%\Switchboard\switchboard-node.exe` on Windows |

`switchboard-node` starts when you sign in:

| System | Runs as | Log |
|---|---|---|
| macOS | LaunchAgent `com.switchboard.node` | `~/Library/Logs/switchboard-node.log` |
| Linux with systemd | User unit `switchboard-node` | `journalctl --user -u switchboard-node` |
| Linux without systemd | A background process | `~/.local/share/switchboard/node.log` |
| Windows | Logon task `SwitchboardNode` | None |

Where the log is a file, it stops at about 4 MB. The end of it moves to a file with `.1` after its name, and the log
starts again empty.

## The desktop app

| What | macOS | Windows | Linux |
|---|---|---|---|
| The app | `/Applications/Switchboard.app`, or `~/Applications` | `%LOCALAPPDATA%\Programs\Switchboard\` | `~/.local/bin/switchboard-app` from the download page's line, or wherever you unpacked it |
| Settings | `~/Library/Application Support/com.glazkov.switchboard.desktop/` | `%APPDATA%\Switchboard\` | `~/.config/Switchboard/` <!-- leakscan: allow --> |
| Logs | `~/Library/Logs/Switchboard/` | `%LOCALAPPDATA%\Switchboard\logs\` | `~/.local/state/switchboard/logs/` |

On Linux, the download page's line used to save the app as `~/.local/bin/switchboard`, which is the name of the home
computer's command. An app that's still there moves to its new name by itself the second time it starts after an
update, or when you install the server. The old name stays as a link to it until the server needs the name.

The app draws a shape with a letter for each agent. To see icons of your own, put PNG files in a folder named
`provider-icons` beside `settings.json`: `claude.png`, `codex.png`, `antigravity.png`, `opencode.png` and `copilot.png`. An account on another
API works the same way, with the name of its preset. In lists of that API's models, the maker's icon shows beside a
model when there is a file for it. Add `-dark` to a name for the dark look and `-small` for small sizes (`codex-dark.png`, `antigravity-small.png`,
`antigravity-small-dark.png`). A file can be up to 512 x 512 pixels and 256 KB, best with a clear background. The app
reads the folder when it starts, and again when its window comes to the front and a file has changed. One that can't be
used is noted in the log, and the shape stays. Put the same PNG files in `~/.local/share/switchboard/provider-icons` on
the home computer (or `provider-icons` in `SWITCHBOARD_STATE_DIR`) for the iPhone and Android apps to use them. They
download new or changed files when they connect and keep them in their cache for offline use.

The settings file is `settings.json`. The log is `Switchboard.log`. Past 2 MB it becomes `Switchboard.log.1`, and
five files are kept. A crash also writes `crash-<time>.txt` beside it, and the ten newest are kept. The log writes
your home folder as `~`. See [Get help](support.md).

## Environment variables

### The app

| Variable | What it does | Default |
|---|---|---|
| `SWITCHBOARD_URL` | The home computer to use for this run, such as `http://192.0.2.10:8130`. Separate several with commas. | The one in Settings |
| `SB_LOG`, or `RUST_LOG` | How much the log keeps, such as `warn` or `debug`. | `info` |
| `SB_LOG_DIR` | Another log folder. | The folder in the table above |
| `SB_SETTINGS` | Another settings file. | The file in the table above |
| `SB_THEME` | `light` or `dark`, whatever Settings says. | The choice in Settings |

### The server

| Variable | What it does | Default |
|---|---|---|
| `SWITCHBOARD_RELEASES` | Where updates come from: `owner/name` for another GitHub repository, or `off` for none. | `nicglazkov/switchboard` |
| `SWITCHBOARD_DOWNLOADS` | The address that new computers download `sb.py` and `switchboard-node` from. | The home computer's own downloads port |
| `SWITCHBOARD_TZ` | The time zone for days in usage and budget. The installer writes it to `~/.local/share/switchboard/env`. | The computer's time zone |
| `SWITCHBOARD_HUB_PORT` | The port the server expects the hub on. | `hub` in `ports.json`, else `8132` |
| `SWITCHBOARD_PORT` | The port the server listens on. | `server` in `ports.json`, else `8130` |
| `SWITCHBOARD_DOWNLOADS_PORT` | The port the downloads are served on. | `downloads` in `ports.json`, else `8131` |
| `SWITCHBOARD_HUB_URL` | The hub's address as the server reaches it. | `http://127.0.0.1:8132` |
| `SWITCHBOARD_CONFIG_DIR` | Another folder for settings files. | `~/.config/switchboard` |
| `SWITCHBOARD_STATE_DIR` | Another folder for state files. | `~/.local/share/switchboard` |
| `SWITCHBOARD_SERVER_JSON` | Another `server.json`. | The one in the settings folder |

### The hub

| Variable | What it does | Default |
|---|---|---|
| `SWITCHBOARD_HUB_LISTEN` | The address and port the hub listens on. | `0.0.0.0:8132` |
| `SWITCHBOARD_HUB_MAX` | The most terminals open at once. A chat open on several devices is one terminal. | `16` |
| `SWITCHBOARD_HUB_MAX_VIEWERS` | The most views of those terminals open at once, over all your devices. | Four for each terminal, so `64` |
| `SWITCHBOARD_HUB_IDLE` | The seconds with no input or output before the hub closes a terminal. `0` means never. | `7200` |
| `SWITCHBOARD_HUB_TUNNEL_LISTEN` | Where the hub listens for paired computers while keys are on. It has to be an address on the computer itself. | `127.0.0.1:8136` |

### The helper and switchboard-node

| Variable | What it does | Default |
|---|---|---|
| `SB_HOME` | The helper's folder. | `~/.claude/switchboard` |
| `SWITCHBOARD_NODE_CONFIG` | Another `node.json`. | `~/.config/switchboard/node.json` |
| `SWITCHBOARD_SB` | The `sb.py` that `switchboard-node` runs. | `~/.claude/switchboard/sb.py` |
| `SWITCHBOARD_PYTHON` | The Python that `switchboard-node` runs `sb.py` with. | The one found on the computer |
| `SWITCHBOARD_RELAY` | The relay to use for this run. | The saved relay |
| `SWITCHBOARD_PAIRED` | Another `paired.json`. | `~/.local/share/switchboard/paired.json` |
| `SWITCHBOARD_NODE_CONTROL` | Where the control API listens. | `127.0.0.1:8137` |
| `SWITCHBOARD_NODE_API_TARGET` | On the home computer, where connections for the server are handed. | The port in `ports.json`, else `127.0.0.1:8130` |
| `SWITCHBOARD_NODE_HUB_TARGET` | On the home computer, where connections for the hub are handed. | `127.0.0.1:8136` |
| `SWITCHBOARD_NODE_API_FORWARD` | On a paired computer, the address that leads to the home computer's server, or `off`. | `127.0.0.1:8130` |
| `SWITCHBOARD_NODE_HUB_FORWARD` | On a paired computer, the address that leads to the home computer's hub, or `off`. | `127.0.0.1:8132` |
| `SWITCHBOARD_NODE_BIND` | The one address and UDP port where this computer listens for your other devices, such as `0.0.0.0:41641`. | Every network, on the port it had last time |

Each of the five addresses, from `SWITCHBOARD_NODE_CONTROL` to `SWITCHBOARD_NODE_HUB_FORWARD`, has to be on the
computer itself, such as `127.0.0.1` and a port.

### The installers

| Variable | What it does | Default |
|---|---|---|
| `SWITCHBOARD_KIT_URL` | The server kit that `get-server.sh` downloads. | The newest public release |
| `NO_COLOR`, `SWITCHBOARD_PLAIN` | Turn colors off in `switchboard setup` when set. | Not set |
