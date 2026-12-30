---
description: How to install Switchboard on your home computer, check it, update it and remove it, reach the board away from home, and what a Windows home computer can do.
---

# Install Switchboard

One Mac or Windows PC is enough. Your chats run on the home computer itself.

Open the [latest release](https://github.com/nicglazkov/switchboard/releases/latest). Under **Assets**, download just one file. The version number is part of its name.

- **Mac** (macOS 11 or later): Open `Switchboard-<version>.dmg` and double-click **Install Switchboard**.
- **Windows** (64-bit): Open `Switchboard-Setup-<version>.exe`. The installer is unsigned. If you see **Windows protected your PC**, check that the file came from the release above. Only then click **More info**, then **Run anyway**.
  If Edge says “isn't commonly downloaded” for the installer from this release, hover over it and choose **...**, **Keep**, the arrow beside **Delete**, then **Keep anyway**.

Click **Take the tour**, then **Skip the tour**. Click **Choose later**, then **Install**. When installation finishes, check **Open Switchboard when I finish** and click **Open Switchboard**.

**Already have a home computer?** Stay on **Connect to your home computer**. On the home computer, open **Settings > Devices > Add a device** and click **Copy link**. Paste it on the second computer and click **Connect**. [Finish connecting](machines.md).

## Set up your first computer

1. Click **Set up this home computer**, then **Check this Mac** or **Check this PC**.
2. Click **Review server setup**. Set **Start at login** to **On** so the board comes back when you sign in. Click **Install and start server**.
3. If Windows asks for network access, allow private networks only on trusted Wi-Fi. Click **Choose how to connect**, then **Choose later**. Leave optional settings off and click **Next** until you can choose **Save with all settings off**.
4. Beside Claude Code or Codex, click **Install** if needed. Follow the prompts in the tab that opens. Choose **Sign in** or **Add account and sign in** and finish signing in.
5. Click **Continue to phones**, **Skip phones and tablets**, then **Skip other computers**. You can pair a phone after your first chat.
6. Click **New chat**. Pick this computer, a folder and the agent you signed in to. Type “What files are in this folder?” and click **Start**. Choose **Review setup**, then **Open the board**. Open the chat to see the reply.
7. If you have the [iPhone app](apps.md#iphone), put both devices on the same Wi-Fi. Open **Settings > Devices > Add a device** on the computer. Scan the QR code in Switchboard on your iPhone. You don't need to enter an address or set up a relay. [Pair a phone](features/pair-a-phone.md).

The rest of this page covers manual installation and maintenance. For Windows startup and removal, see [A Windows home computer](#a-windows-server).

## What you need

| Part | Runs on | Also needs |
|---|---|---|
| The home computer | macOS, Linux or [64-bit Windows](#a-windows-server) | Ports 8130, 8131 and 8132 free. The installer checks, names the program that has one, and can [use another](#when-a-port-is-taken). It doesn't need Claude Code |
| Each computer with Claude Code | macOS, Linux or Windows | Claude Code, installed and signed in |
| The app | macOS 11 or newer, 64-bit Windows, or Linux x86_64 | On Linux check the [graphics requirements](apps.md) |

The installer brings Python 3.13 for Switchboard's own use, in `~/.local/share/switchboard/python`, for the home
computer and for the computers you add. Where that build doesn't run, the computer needs its own Python 3.9 or
newer. A Mac has Python once the command line tools are installed, which `xcode-select --install` does. Most
Linux systems come with it. Windows Setup includes a private copy under `%LOCALAPPDATA%\Switchboard\python`.

Pick a home computer that stays on, such as a desktop that never sleeps. If you have only one computer, it's
the home computer too. On a laptop, the board is out of reach for every other device while the laptop sleeps.

!!! note ""
    Keep the home computer on a network that only you can reach, such as your home network or Tailscale. Switchboard
    has no passwords, so anyone who can reach its ports can see and run your chats. Never
    forward the ports to the internet. See [Privacy and security](privacy.md#no-passwords-on-purpose).

## Manual installation on Mac or Linux

### Run the installer

=== "macOS"

    Open Terminal on the home computer and run:

    ```sh
    curl -fsSL https://github.com/nicglazkov/switchboard/releases/latest/download/get-server.sh | bash -s -- --kit https://github.com/nicglazkov/switchboard/releases/latest/download/switchboard-server-kit.tar.gz
    ```

=== "Linux"

    Open a terminal on the home computer and run:

    ```sh
    curl -fsSL https://github.com/nicglazkov/switchboard/releases/latest/download/get-server.sh | bash -s -- --kit https://github.com/nicglazkov/switchboard/releases/latest/download/switchboard-server-kit.tar.gz
    ```

    If you choose to start the server at login and use systemd, you can keep it running after logout with this optional command:

    ```sh
    sudo loginctl enable-linger $USER
    ```

On macOS and Linux, the line downloads the server kit, one archive with everything the installer needs, from the
newest release. It checks the kit's SHA-256 and runs the installer from it. `--kit` says where the kit is.
The explicit address also works with copies of the script that have no default kit address.

In a terminal, the installer first checks the computer: its system, Python, the three ports, disk space, and
whether it runs on a battery. It keeps the full output in `~/.local/share/switchboard/logs/install.log` and
shows a step's last lines when that step fails.

On the first install, the installer also sets up the helper on the home computer and links it, so the home
computer's own chats show on the board. `--no-link` skips this, and `switchboard link` does it at any time.

To build from source, see [Building](building.md).

### Answer setup's questions

On Mac and Linux, starting the server at login is optional. Press Enter to leave it off.
In interactive setup, **Connection** controls how paired devices reach the home computer.
**Same network** uses no relay. **Choose later** keeps the current choice. You can change it in **Settings → Connections**.

The four numbered steps follow.

1. The home computer's address, which the app and your other computers use to reach it. Setup lists the
   addresses it found: the computer's address on your network, its Tailscale name when Tailscale is running, and
   its own name. Pick one, or type another. The Tailscale name works away from home too.
2. Your computers. For another Mac or Windows PC, skip the manual options and [use a device invitation](machines.md).
3. Each computer's Claude folder, the folder where new chats start. Setup lets you browse the computer's folders.
4. The optional settings. They're all off, and pressing ++enter++ leaves them off. Type `c` to go through them one
   at a time. Each one says what it does, what it sends or changes, and whether it uses your Claude plan. `b` goes
   back a step. Nothing is saved until the end, so if you quit halfway, they stay as they were. The last lines say
   what's on and where to change it.

When an update brings a new optional setting, it starts off. The next `switchboard setup` mentions it once, or the
installer does if you run the update in a terminal.

To run setup again later, run:

```sh
switchboard setup
```

It changes the address and keeps your other settings. If keys only is on, it stays on.

## What the installer sets up

<figure class="sb-fig" markdown="0">
--8<-- "docs/diagrams/install-parts.svg"
<figcaption>Figure 1. The installer starts three services on the home computer. Each kind of device talks to one
of them.</figcaption>
</figure>

The installer changes nothing outside your own account. It sets up:

| Part | Where | What it does |
|---|---|---|
| The server | `~/.local/share/switchboard/app`, port 8130 | Keeps the board and answers the apps |
| The downloads | Port 8131 | Hands the helper to a computer you add, so it isn't fetched from the internet |
| The hub | `~/.local/bin/switchboard-hub`, port 8132 | Carries chat terminals and the links from your computers |
| The `switchboard` command | `~/.local/bin` | See [Commands](commands.md) |

On Mac and Linux, starting the server at login is off by default on a new install. This is separate from opening the desktop
app at login. After a restart, run `~/.local/bin/switchboard start` in a terminal on the home computer.

To start the server, downloads and hub when you sign in, turn on **Start at login** during server setup or
use `--service` with the terminal installer. This uses LaunchAgents on a Mac and systemd user services on Linux.
To turn it off, install again with `--no-service`.

The figure doesn't draw a second use of the hub: the app also connects to port 8132 when you open a chat's
terminal.

### Installer options {#installer-options}

Flags for the installer go at the end of the line, after the `--kit` address.

| Flag | What it does |
|---|---|
| `--hub-binary PATH` | Uses this `switchboard-hub` in place of a ready-made or built one |
| `--node-dir DIR` | Takes the `switchboard-node` builds for other systems from this folder, to hand to computers you add |
| `--no-hub` | Installs without the hub: no terminals and no adding a computer with a code. Removes one that's already installed |
| `--no-service` | Doesn't start the server when you log in, and removes what an earlier install set up for that. Updates keep it that way |
| `--service` | Starts the server at login again, after `--no-service` |
| `--no-start` | Installs, and starts nothing |
| `--no-setup` | Skips first-run setup |
| `--no-link` | Doesn't link the home computer to its own server |
| `--keys` | Turns device keys on. See [With device keys](#with-device-keys) |
| `--other-ports` | Uses a free port in the place of one another program has. See [When a port is taken](#when-a-port-is-taken) |
| `--ports A,B,C` | Uses these ports for the server, the downloads and the hub |
| `--set SETTING=on` | Turns an optional setting on, or off with `=off`. Repeat it for more. See [Optional settings without questions](#optional-settings) |
| `--yes`, `-y` | Asks nothing, and skips first-run setup |
| `--plain` | Prints plain lines with no colors or spinner |
| `--uninstall` | Removes the home computer's software. See [Uninstall](#uninstalling) |

`get-server.sh` itself takes `--kit URL|FILE` and `--sha256 HEX`. Every other flag goes to the installer.

### When a port is taken {#when-a-port-is-taken}

When something else already uses 8130, 8131 or 8132, the installer says which program it is, and whether it is
another Switchboard. If it can't find the name, it says so. It never stops the other program.

In a terminal it asks whether to use other ports. In an install that asks nothing, add `--other-ports`, or
`-OtherPorts` on Windows. The installer tries ten higher at a time, so for 8130 it tries 8140, then 8150.
If it reaches the end of the range, it checks for a free port starting at 8140.

The ports are kept in `~/.config/switchboard/ports.json`. Updates use them too, and the lines and codes for adding a
computer carry them. The app's own setup offers the same with a button.

If you change the ports of a home computer you already use, devices paired with a [device key](#with-device-keys) go
on as they were. The home computer updates its download links and local addresses. If the change stops
partway through, the server finishes it on its next start. The desktop app can follow a local server it
set up. On other devices that connect by address, tell them the new port.

- On a phone, open **Connect by address**. On a desktop, open **Server addresses** in Settings.
  Enter the same host with its new server port, for example `studio.local:8140`. Check both addresses and choose
  **Replace**. If you have several addresses for the same host, add the new one and remove the old one yourself.
  Update each address you use, including VPN addresses.
- On a computer linked by hub address, run `switchboard-node status` to see its current machine name.
  Get a new code and the new hub address from the home computer. Check the address, then run
  `switchboard-node pair HOST:PORT CODE --name NAME --replace` with that **hub** port and the same machine name.

An update leaves the home computer's own `switchboard-node` as it is, and one from version 0.9.33 or older doesn't
find the server on other ports. `switchboard status` then prints the line that replaces it.

### Optional settings without questions {#optional-settings}

An install that asks nothing leaves every optional setting off, and an update leaves them as they are. To turn some
on as you install, add `--set` for each one:

```sh
scripts/install/install-server.sh --yes --set ai_chat_names=on --set notifications=on
```

| Name | Setting |
|---|---|
| `ai_ask_cards` | Summarize waiting chats |
| `ai_chat_names` | Name new chats |
| `ai_auto_machine` | Let Claude pick for Auto |
| `ai_stop_check` | Check before putting a chat to sleep |
| `setup_subagent_rule` | Subagent model rule |
| `setup_explore_agent` | Explore agent on Sonnet |
| `setup_compact_window` | Compact long chats at a set size |
| `setup_shared_context` | Share context between Claude and Codex |
| `notifications` | Phone notifications, all kinds |

`switchboard setup --options` lists the names on your version, and which are on. A name it doesn't know changes
nothing, and the install still finishes. [Settings](settings.md#ai-and-your-claude-setup) says what each one does.

### Host your own kit {#host-your-own-kit}

Each release has a server kit. To make your own, run this in a copy of the repository:

```sh
scripts/install/pack-server-kit.sh --base https://kit.example.com/switchboard
```

Replace `https://kit.example.com/switchboard` with the folder you will serve the files from. The script writes
three files to `dist/server-kit/`: the kit, its `.sha256` file and a `get-server.sh` that downloads from your
folder. Put all three there, then install with:

```sh
curl -fsSL https://kit.example.com/switchboard/get-server.sh | bash
```

With no web server at all, copy the kit and `get-server.sh` to the new computer and run
`bash get-server.sh --kit switchboard-server-kit.tar.gz`.

## Check that it works

On the home computer, run:

```sh
switchboard status
```

It answers with one line for each part:

```text
Switchboard on this computer (launchd)
  server     http://127.0.0.1:8130  running
  hub        http://127.0.0.1:8132  running
  downloads  http://127.0.0.1:8131  running
```

The word in parentheses is how the parts run: `launchd` on a Mac, `systemd` on Linux, or `plain` for background
processes. A part that says `not answering` has stopped. To see why, run:

```sh
switchboard logs
```

See [Troubleshooting](troubleshooting.md).

## Update

The app offers a new version and installs it when you say so. To update the home computer, open **Settings** in
the app, select **Server**, and select **Update server**, or run the install line again. You keep your
computers, settings and history. The helper on each computer updates with one command. See
[Updates](updates.md).

## Uninstall {#uninstalling}

On Windows, finish your chats. Open **Settings > Server > Remove home server**, then **Click again to remove**.
This keeps settings and history. [Remove the desktop app](apps.md#remove-the-app) separately.

Alternatively, to remove the home server **and the helper** but keep the desktop app, run this in PowerShell and confirm.

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File "$env:LOCALAPPDATA\Switchboard\switchboard.ps1" uninstall
```

On Mac or Linux, open a terminal and run this command to remove the home server and local helper.

```sh
~/.local/bin/switchboard uninstall
```

It takes the helper out of Claude Code, removes `switchboard-node`, the home computer's software and
Switchboard's own Python, and then lists what it removed and what it left. It asks before it starts. You can run
it in a terminal inside Switchboard: the parts that keep that terminal open go last, after the list. If it was
stopped halfway, run it again.

| Flag | What it does |
|---|---|
| `--purge` | Also deletes your settings, history and logs, this computer's device key and list of paired devices, the app's settings and caches, and the dated copies Switchboard made of Claude Code's own files. Without it they are kept, so you don't have to pair again after you reinstall |
| `--yes`, `-y` | Skips the questions. With `--purge`, that includes the one about saved keys |

With `--purge` it asks a second time before it removes saved keys: account and tool keys in the computer's own key
store, the ssh key a home computer uses, and the line in `~/.ssh/authorized_keys` that lets a home computer in.

Some things always stay, and the list names each one that's there:

- The folders of accounts you added (`~/.claude-<name>`, `~/.codex-<name>`), because they hold chats and sign-ins.
- Backups of the home computer (`home-backup`), with `--purge` too. Delete the folder yourself if you don't want them.
- A copy of `CLAUDE.md` with lines that aren't in your current one.
- Files in `~/.config/switchboard` that Switchboard didn't make.
- The app on a Mac and on Linux.
- Codex chats that are still running, with the helper's folder and Switchboard's own Python, which they use. Delete
  those two folders when the chats have ended. On Linux, removing an older `switchboard-node` can end the chats that were
  started from Switchboard, and `switchboard uninstall` says so before it asks.
- Settings of the computer: a firewall rule on Windows, and services that keep running after you log out on Linux.
- The host keys in `~/.ssh/known_hosts` of computers you added over ssh.
- Anything it couldn't check, with the reason: a folder it can't read or that is a link, a key store that doesn't
  answer, or Codex chats when `tmux` can't say whether any still run.

To remove only the home computer's software, run the install line with `--uninstall` at the end:

```sh
curl -fsSL https://github.com/nicglazkov/switchboard/releases/latest/download/get-server.sh | bash -s -- --kit https://github.com/nicglazkov/switchboard/releases/latest/download/switchboard-server-kit.tar.gz --uninstall
```

From a copy of the repository, `scripts/install/install-server.sh --uninstall` does the same. On Windows, run
`powershell -ExecutionPolicy Bypass -File scripts\install\install-server.ps1 -Uninstall`.

This stops and removes the three services, the server, the downloads, the hub and the `switchboard` command. It
keeps your settings and history, leaves the helper in Claude Code, and lists everything that's still there, from
the same list as `switchboard uninstall`. On Windows it removes the contents of the default
`%LOCALAPPDATA%\Switchboard` folder, logs included, except for a linked node or Python still in use by the helper.
Move any personal files out of that folder first.

On Windows, a second server run from its own folder (`SWITCHBOARD_BASE`) only removes that folder's own files. The
logon tasks, helper, app and settings of the other one stay.

A helper on the home computer that is linked to this same home computer is removed with it. A helper that is
linked to another home computer is left alone, and the uninstall says so.

The helper on your other computers and the app stay until you remove them there. See
[Remove a computer](machines.md#remove-a-computer) and [The apps](apps.md).

## Away from home {#away-from-home}

Use Tailscale or a relay away from home. Never forward ports to the internet.

Device keys identify your devices and encrypt the connection.
You also need a way to reach the home computer. Choose one in **Settings > Connections**.

- **My own Tailscale** uses your existing network. Set up Tailscale on both devices.
- **Same network** uses a reachable home address. It does not restrict connections to a particular Wi-Fi network.
- **My own relay** uses an HTTPS relay you provide. Its operator can see connection details even when data travels directly.
- **Switchboard relay** is available only in builds with a relay address, and only if you choose it.

Changing this choice leaves existing server addresses alone. See [Pair a computer](features/pair-a-computer.md)
and [Pair a phone](features/pair-a-phone.md).

Without device keys, use a VPN. With [Tailscale](https://tailscale.com):

1. Install Tailscale on the home computer and on each device you take with you, signed in to the same account.
2. Connect the app once at home. The home computer passes on its Tailscale address and name, and the app keeps
   them. You can also type the name in **Settings**, **Server**, **Server addresses**.
3. Away from home, turn Tailscale on on the device.

A computer added with the command while keys were off keeps the one address from the line you pasted. For a laptop that runs chats and
leaves home, pick the Tailscale name in `switchboard setup` before you add it.

## With device keys

!!! note ""
    The server installer turns on device keys after a fresh home computer links itself. Updates keep your choice. To skip this step, use `--no-keys` or `-NoKeys` on Windows.

A device key is a key that a computer or phone makes for itself. With device keys, a computer joins your home
computer with a pairing link. If the app asks for an address, enter the IP address and port shown in **Settings > Devices**.
A short code needs a relay both devices can reach. Turn keys on at install, as below, or
later, from the desktop app or with `switchboard keys on`. See
[Pair a computer](features/pair-a-computer.md#turn-keys-on).

### Install a home computer with keys on

To also get a pairing offer, add `--keys` or `-Keys` on Windows.

=== "macOS"

    ```sh
    scripts/install/install-server.sh --keys
    ```

=== "Linux"

    ```sh
    scripts/install/install-server.sh --keys
    ```

=== "Windows"

    ```powershell
    powershell -ExecutionPolicy Bypass -File scripts\install\install-server.ps1 -Keys
    ```

    On Windows, keys need the hub, so the copy you install from must carry `switchboard-hub.exe`. See
    [A Windows home computer](#a-windows-server).

The installer installs as usual, links the home computer to itself, turns keys on and prints a code and a link
for the next computer. A code needs a relay, so without one the installer prints a link only. The code and the
link each work once, for ten minutes. For another, run:

```sh
switchboard code
```

### Manual pairing from a kit {#add-a-computer-with-a-code-or-a-link}

The [desktop app](machines.md) already includes the helper on Mac and Windows. These steps are for a manual install.

On the computer you are adding, unpack the full server kit from the [latest release](https://github.com/nicglazkov/switchboard/releases/latest).
In the folder containing `agent` and `scripts`, use the command for your system. These examples use the programs in the kit, which a plain source checkout lacks.

=== "macOS"

    ```sh
    bash scripts/install/install-agent.sh --pair K7PM-2XQ9 --sb ./agent/sb.py --node ./native/dist/switchboard-node-mac
    ```

=== "Linux"

    ```sh
    bash scripts/install/install-agent.sh --pair K7PM-2XQ9 --sb ./agent/sb.py --node ./native/dist/switchboard-node-linux
    ```

=== "Windows"

    ```powershell
    powershell -ExecutionPolicy Bypass -File .\scripts\install\install-agent.ps1 -Pair K7PM-2XQ9 -Sb .\agent\sb.py -Node .\native\dist\switchboard-node.exe
    ```

Replace `K7PM-2XQ9` with your code, or with the whole link in quotes.

| Flag | What it does |
|---|---|
| `--node PATH` (`-Node`) | The `switchboard-node` program to install. `--pair` needs either this or `--server`, because the helper has no public download address yet |
| `--server ADDR` (`-Server`) | Downloads `switchboard-node` from a home computer that still answers by address |
| `--relay URL` (`-Relay`) | The relay to find the home computer through, when a short code needs one and the computer has none set |

## A Windows home computer {#a-windows-server}

Windows Setup includes the server, hub, helper and link program. Review the ports and leave **Start at login**
on to reconnect after a restart. If a port is busy, let Switchboard choose another. If setup stops, open
Switchboard and try again. Leave this PC awake and signed in when using your phone.

On your home Wi-Fi, allow private network access if Windows Firewall asks. Setup adds no firewall rule. For [direct pairing](troubleshooting/app-cant-find-home.md#check-the-firewall), check the UDP port in **Settings > Devices**. The default TCP ports are 8130 for the board, 8131 for downloads and 8132 for the hub (computer links and terminals). If setup chose different ports, use those instead. Keep access private. If access is blocked, the PC can still run locally. See [Pair a phone](features/pair-a-phone.md).

Use **Settings > Server** to check for updates. On the PC connected to its local server, choose **Remove home
server** and confirm to disconnect devices and remove the server and its sign-in tasks. The app, helper,
settings and history stay on the PC.

### Installing from source or a server kit

What a Windows home computer can do depends on the copy you install from. The hub is the part that carries
terminals and adding a computer with a code. On Windows the installer installs the hub only when the copy
carries `native\dist\switchboard-hub.exe`. The full server kit carries it. With the hub installed, OpenSSH is optional for code linking. A plain copy of the repository doesn't, and
the installer then says "This copy has no switchboard-hub.exe (native\dist), so there is no hub". With the hub in
place, it says "The hub is here (terminals, and linking computers with a code)".

| | Without the hub | With the hub |
|---|---|---|
| Terminals | The board works, but a chat's terminal doesn't open in the app | Open in the app |
| Adding computers | Over ssh only, this PC included, so each one needs an ssh server. On Windows that is the OpenSSH Server feature. See [Add your computers](machines.md#over-ssh) | With a code, and no ssh server. This PC links itself to its own server, so its chats show on the board |
| Device keys | No | A fresh standard install turns keys on after linking this PC. Use `keys on` to enable them later. Other computers and phones can pair with it |
| Logon tasks | Two: the server on port 8130 and the downloads on port 8131 | Three: `SwitchboardHub` on port 8132 as well |
| Firewall rule the installer prints, to run as administrator | Ports 8130 and 8131 | Ports 8130, 8131 and 8132. Use the ports chosen during setup |

Either way:

- Choose sign-in startup in **Settings** under **Server**. The tasks run when you sign in. With startup off,
  use `powershell -NoProfile -ExecutionPolicy Bypass -File "$env:LOCALAPPDATA\Switchboard\switchboard.ps1" start` after a restart.
- A standard installation with scheduled tasks supports restarts and [updates from the app](updates.md#the-server).
  The tasks can stay installed with their sign-in triggers off.
- If you installed with `-NoTasks`, use the PowerShell script for server controls. See [Commands](commands.md).

`install-server.ps1` takes these flags:

| Flag | What it does |
|---|---|
| `-HubBinary PATH` | Uses this `switchboard-hub.exe` in place of the one in `native\dist` |
| `-NodeDir DIR` | Takes the `switchboard-node` builds for the downloads from this folder first |
| `-NoHub` | Skips the hub: no terminals, and computers are added over ssh. Removes one that's already installed |
| `-NoLink` | Doesn't link this PC to its own server |
| `-Keys` | Turns keys on at the end and prints a code for the next computer |
| `-OtherPorts` | Uses a free port in the place of one another program has. See [When a port is taken](#when-a-port-is-taken) |
| `-Ports A,B,C` | Uses these ports for the server, the downloads and the hub |
| `-NoStart` | Installs, and starts nothing |
| `-NoSetup` | Skips first-run setup |
| `-NoTasks` | Registers no logon tasks and removes this install's own, so the server doesn't start when you sign in. Use it for updates too |
| `-Set "SETTING=on"` | Turns optional settings on or off. Put commas between more than one |
| `-Uninstall` | Removes the home computer's software. Settings and history are kept |
