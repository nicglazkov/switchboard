---
description: How each part of Switchboard updates, the app, the home computer and the helper on each computer, how the update key keeps a release genuine, and what happens when a new version doesn't start.
---

# Updates

<p class="sb-meta">Last validated: Nov 22, 2026</p>

This page is for anyone who runs Switchboard and wants to update it. Switchboard has three parts, and each one
updates separately. Nothing installs on its own, and an update never changes your settings, your computers or
your history.

| Part | Where it runs | How it updates |
|---|---|---|
| The app | The computer you look at the board from | It looks for a new version once a day and offers it at the top of the window. |
| The home computer's software | Your home computer, the one of your computers that runs Switchboard itself | You click **Update server** in the app's Settings. |
| The helper, `sb.py`, and the link program, `switchboard-node` | Every computer you added | You run the install line again on that computer. |

The helper is the small program on each computer that reports its chats to the home computer.

## How it works

### Where updates come from {#where-updates-come-from}

By default, the app asks your home computer for updates, and the home computer reads the newest release of
[nicglazkov/switchboard](https://github.com/nicglazkov/switchboard/releases) on GitHub. Builds configured with a
direct update feed can also check that feed directly (sending a Switchboard desktop User-Agent and ordinary
connection details, with no chat text or plan usage).

<figure class="sb-fig" markdown="0">
--8<-- "docs/diagrams/updates-flow.svg"
<figcaption>Figure 1. The app asks only your home computer. The home computer fetches the list from GitHub and
passes it on unchanged, and the app is the one that checks it.</figcaption>
</figure>

1. The app asks the home computer whether there is a newer version.
2. The home computer reads the newest release on GitHub. It keeps the answer for 5 minutes, so several apps
   asking at once cause one request.
3. GitHub returns `latest.json`, the list of builds, and `latest.json.sig`, the signature of that list.
4. The home computer passes both to the app exactly as it received them.
5. The app checks the signature with its update key and decides whether to offer the version.

The download takes the same path, which the figure doesn't draw: the app downloads the new version through the
home computer, which fetches the file from the GitHub release.

### Why you can trust an update {#why-you-can-trust-an-update}

Every release is signed with a private key that only the publisher holds. The matching public key, known as the
update key, is built into the app. The app uses it in three checks:

1. The signature. The app ignores a list that isn't signed with the release key.
2. The version. The app offers a build only when its version isn't older and its build number is newer, so
   nothing can move you back to an old release.
3. The file. The app compares the downloaded file's size and SHA-256 with the signed list, and deletes the file
   if either is wrong.

So neither your home computer nor GitHub can change what the app installs.

The home computer checks its own updates too. It has the update key from the kit it was installed from. Before it
downloads a new version, it reads that release's list and signature and stops if the signature is missing or wrong,
or if the list is for another version. It installs the download only if its SHA-256 is the one in the signed list.
When an update is refused, **Settings**, **Server** says why.

The install line doesn't check the signature. It checks the kit against the `.sha256` file next to it, which catches
a damaged download but not a file that somebody swapped along with its number.

### Builds without updates {#builds-without-updates}

A build of the app that was made without an update key can't check that a new version is genuine, so it never
offers one. **Settings**, **Updates** says "Updates are off in this build" and shows **How builds get updates**
in place of **Check now**. A development build, which has no build number to compare, says the same.

The apps on the releases page have the key. If you build the app yourself, see
[Building and releasing](building.md#updates).

## Update the app

### Prerequisites

- The app has an update key. The apps on the releases page do.
- The app is connected to your home computer, and the home computer can reach GitHub.
- The app is in a folder that your account can change. If it can't write there, the app says so before it
  downloads anything.

### Check for a new version

The app looks 90 seconds after it opens, and then once a day. To look now, open **Settings**, select **Updates**,
and click **Check now**. When there is a new version, **Update ready** appears at the top of the window.

The same notice lists waiting server and helper updates by computer. The desktop app checks that list
every two minutes. On iPhone, turn on **Show waiting updates** to see the server and helper list.
Choose **Later** to hide an offer until a new version arrives. A failed installation appears again so
you can check it. **Check now** brings back a desktop app update you put off.

### Choose when to install it

Click **Update ready**, then pick one:

- **Update and restart** downloads the new version, installs it and opens Switchboard again.
- **Install on quit** downloads the new version now and installs it the next time you quit.
- **Close** closes the panel without downloading anything.

**What's new** in the same panel opens the release's notes. While the update is in progress, the label at the top
of the window says **Downloading** with a percentage, **Installing** or **Updates on quit**. A download that was
interrupted continues from where it stopped. **Cancel scheduled update** cancels an update that is waiting for you to quit.

Your chats keep running during an update, because they run on their own computers and not in the app.

## Update the home computer {#the-server}

1. Open **Settings** and select **Server**. When the newest release has a newer version of the home computer's
   software, the **Updates** group says **Version 0.9.0 is ready**, with the real version number.
2. Click **Update server**.

The page shows four steps: **Download**, **Check**, **Install** and **Restart**. Your chats keep running, and the
app reconnects automatically when the home computer is back. **What's new** opens the release's notes.

!!! note ""
    Windows installations without standard scheduled tasks, servers started by hand and versions older than 0.8.11
    can't update themselves from the app. Update them by hand. The same goes for one installed from a kit that was
    made without an update key. It says "This server has no release key".

    On Windows, that means getting the new version and running `install-server.ps1` from it on that PC. The steps are
    under **Windows** in the next section.

    A home computer on a Mac or Linux that you set up from inside the app, with version 0.9.23 or older, can't take
    0.9.24 or newer from the app either: **Update server** fails. Run the install line below on it once. Later updates
    work from the app again.

### Move a Linux home computer from a checkout to a release

If Settings shows a checkout, keep its folder and service definitions for at least 24 hours
of successful use after the move. The installer does not keep those for you.

1. Record the running version, service names, user, startup settings and paths to settings and data.
   Save the service files and their overrides outside the installation. Back up the home data privately.
   Keep the checkout at its current revision.
2. Stop the old services before starting the release. Use the same user and data folders.
   Run the release installer below. Never run two servers against the same data.
3. In Settings, open Server. Check the version and read the server, hub and downloads logs.
   Check paired devices, settings, History and an existing chat. Restart from the app and check again.
4. To go back, stop the release services and disable their automatic start. Save a separate copy
   of the current data so later work is kept. Restore the original service files and overrides,
   run `systemctl --user daemon-reload` for user services and restore their previous startup settings.
   Start the original services from the saved checkout and repeat the checks. If an older version
   cannot read the current data, stop it and keep both backups for recovery.

### Update the home computer by hand

Updating by hand keeps your computers, settings and history.

=== "macOS and Linux"

    Run the install line again on the home computer:

    ```sh
    curl -fsSL https://github.com/nicglazkov/switchboard/releases/latest/download/get-server.sh | bash -s -- --kit https://github.com/nicglazkov/switchboard/releases/latest/download/switchboard-server-kit.tar.gz
    ```

    For a home computer older than 0.8.11, **Settings**, **Server** shows this line under **Update this server manually**,
    with **Copy command**. If you installed from a copy of the repository, you can get the new code and
    run `scripts/install/install-server.sh` again instead.

=== "Windows"

    Get the new version, as a copy of the repository or as the server kit from the release. Then run its installer
    in PowerShell, from that folder:

    ```powershell
    powershell -ExecutionPolicy Bypass -File scripts\install\install-server.ps1
    ```

    If any part of the update fails, the installer puts the old server back, starts it, and says which version is
    running. If a file is in use and the old server can't go back, it stays in `%LOCALAPPDATA%\Switchboard\old`.
    Restart the PC and run the installer again, and it goes back first.

=== "Started by hand"

    If you start `server/server.py` yourself from a copy of the repository, get the new code and start it again.

After the home computer is updated, the files it hands to computers you add are the new version's.

## Update the helper on a computer

The helper doesn't update automatically, and the installer keeps a helper that is already there unless you add
`--update` on Mac or Linux, or `-Update` in PowerShell.

Update the home computer first. Until a computer's helper is version 0.9.25 or newer, its page in **Settings** doesn't
show **Install** and **Update** for Claude Code and Codex. Switching a chat to another agent, sub-chats and
picking a Gemini model need version 0.9.26 or newer on both. The list of what an agent needs from you and the new
rules for sleeping chats need 0.9.27 or newer on both. Answering Antigravity's
permission questions needs 0.9.28 or newer on both.

=== "macOS and Linux"

    On the computer, run:

    ```sh
    curl -fsSL http://192.0.2.10:8131/install-agent.sh | bash -s -- --server 192.0.2.10 --update
    ```

=== "Windows"

    On the computer, in PowerShell, run:

    ```powershell
    & ([scriptblock]::Create((iwr -UseBasicParsing http://192.0.2.10:8131/install-agent.ps1).Content)) -Server 192.0.2.10 -Update
    ```

Replace `192.0.2.10` with your home computer's address. If the downloads port changed, replace
`8131` in the URL and pass the same number with `--downloads-port` or `-DownloadsPort`.

This replaces `sb.py` with the one your home computer hands out and sets it up in Claude Code again. To replace
`switchboard-node` as well, get a new code with `switchboard setup --code` on the home computer and add
`--code` and the code (`-Code` in PowerShell) to the same line. If you gave the computer a name with `--name` when
you added it, pass the same name again. See [Add your computers](machines.md).

## Rolling back

Switchboard puts the old version back automatically when a new one doesn't start. There is no button that goes
back to an older release.

- The app: Switchboard keeps the old version until the new one has run for 20 seconds. If the new one crashes
  or won't start before then, the next launch puts the old one back and opens it. The app tells you once and
  doesn't offer that build again on its own. To try it anyway, open **Settings**, select **Updates**, and click
  **Check for this version again**.
- The home computer: Switchboard keeps the old version until the new one answers. If the new one hasn't
  answered after a minute, it puts the old one back and starts it again, and **Settings**, **Server** says what
  happened. **Update server** tries again. An update that fails before it starts installing, such as a download that
  isn't signed by us, changes nothing and restarts nothing.

On Linux with systemd, an update writes the service files again. Put your own settings for the server, such as
`SWITCHBOARD_TZ`, in `~/.config/switchboard/server.env`, one `KEY=value` per line. An update leaves that file alone.

An update replaces only the program, so a version that was put back finds your settings as they were.

To go back to an older version of the app on purpose, uninstall the app and install the older release. The
installer refuses to replace a newer version with an older one.

## Change where updates come from

By default the home computer reads the releases of `nicglazkov/switchboard` on GitHub. You can change that on the
home computer:

- To read another GitHub repository, set the environment variable `SWITCHBOARD_RELEASES` to `owner/name`.
- To never look at GitHub, set `SWITCHBOARD_RELEASES` to `off`.
  `off` also turns off the daily look for [model notes](settings.md#model-notes).
- To use your own download page, write `{"url": "http://192.0.2.10/app"}` to
  `~/.config/switchboard/downloads.json`. The home computer then reads `latest.json` and `latest.json.sig` from
  that page instead of GitHub.

Replace `192.0.2.10/app` with the address of your page. The app still accepts only a list that is signed with its
own update key, wherever the list comes from. See [Building and releasing](building.md#updates).

## Troubleshooting

### Settings says "Couldn't check for server updates" or "Couldn't check for updates"

The home computer couldn't reach GitHub or your download page, or the release has no list yet. The message says
which.

1. Check that the home computer has an internet connection.
2. Click **Check now** again. The app also tries again the next day.

### The top of the window says Update failed

The download or the install didn't finish, and the version you had is still in place.

1. Click **Update failed** to read why.
2. If the message says Switchboard can't update itself where it is, move the app to a folder of your own, such as
   Applications on a Mac.
3. Choose **Update and restart** again.

### The app says a version didn't start and the one before it was put back

The new version crashed or didn't open in its first 20 seconds, so Switchboard went back to the old one.

1. Keep using the version you have. The app offers the next release as usual.
2. To offer the same version once more, open **Settings**, select **Updates**, and click **Check for this version again**.
3. If it fails again, report it. See [Get help](support.md).

### The server can't tell its version {#version-unknown}

Its files don't all come from one version, or it runs from a copy with no `VERSION` file. It won't update itself
then, because it can't tell a newer version from an older one. Run the install line again on the home computer.

### An update is already running

Only one update or install of the home computer runs at a time. Wait until the first one ends, then try again. If it
never ends, restart the home computer.

### Update server isn't offered

1. Check the line under the version in **Settings**, **Server**. It says why this home computer can't update
   itself, for example because Windows could not verify the sign-in tasks.
2. If it says the app can't check releases, the app was built without an update key. Use an app from the releases
   page.
3. Update the home computer by hand.
