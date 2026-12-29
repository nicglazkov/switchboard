---
description: How to get, connect, update and remove the Switchboard desktop app for macOS, Windows and Linux, and where the iPhone and Android apps stand.
---

# The apps

<p class="sb-meta">Last validated: Nov 22, 2026</p>

!!! note ""
    The desktop app is available for macOS, Windows and Linux. There is no phone app to download today.

This page covers getting, connecting, updating and removing the desktop app, and where the phone apps stand. The
app shows the board, the view of every chat that your home computer keeps. The home computer is the one of your
computers that runs Switchboard itself.

## What each app can do today

[Compare features across all five platforms](platforms.md).

| App | Where it stands | How you get it |
|---|---|---|
| macOS | Available | `Switchboard-<version>.dmg` |
| Windows | Available | `Switchboard-Setup-<version>.exe` |
| Linux | Available | `Switchboard-linux-x86_64.tar.gz`, or the plain `Switchboard-linux-x86_64` program |
| iPhone | Exists, but you can't get it | Not on the App Store or TestFlight |
| Android | Being written | Nothing to install |

The desktop apps share the board, History, Files, Library and Settings. Chat terminals require the hub on the home computer. See
[Terminals](terminals.md).

## Get the desktop app

### Prerequisites

- A home computer, or this computer if you are ready to make it the home computer. See
  [Install Switchboard](install.md).
- One of these: macOS 11 or later on Apple silicon or Intel, 64-bit Windows, or x86_64 Linux with a Vulkan
  driver, libxkbcommon, and X11 or Wayland.

### Download the app

Download the file for your system from the
[latest release](https://github.com/nicglazkov/switchboard/releases/latest).

### Install it

=== "macOS"

    1. Open the disk image.
    2. Double-click **Install Switchboard**.
    3. Choose whether Switchboard opens at login and whether it's added to the Dock. Both are off until you turn
       them on.

    The installer copies the app to Applications. If Applications needs an administrator password, it uses the
    Applications folder in your home folder instead and never asks for the password.

=== "Windows"

    1. Run `Switchboard-Setup-<version>.exe`.
    2. Choose whether Switchboard opens at login and whether it gets a desktop shortcut. Both are off until you
       turn them on.

    The installer needs no administrator rights. It puts the app in `%LOCALAPPDATA%\Programs\Switchboard`, with a
    Start menu shortcut and an entry in Windows Settings under Apps. To install from a script, see
    [Commands](commands.md#the-desktop-installer).

=== "Linux"

    Unpack `Switchboard-linux-x86_64.tar.gz` and run `Switchboard` from the folder. The archive also holds a
    `.desktop` file and an icon for your launcher, the license notices and the server kit.

    The plain download is the app alone. Make it runnable first:

    ```sh
    chmod +x Switchboard-linux-x86_64
    ```

    Nothing is installed outside the folder you unpacked. The `.desktop` file starts the app as `switchboard-app`. To
    use it, run these in that folder:

    ```sh
    mkdir -p ~/.local/bin ~/.local/share/applications ~/.local/share/icons
    ln -s "$PWD/Switchboard" ~/.local/bin/switchboard-app
    cp switchboard.desktop ~/.local/share/applications/
    cp switchboard.png ~/.local/share/icons/
    ```

### Connect it to your home computer

To join an existing home, open **Settings > Devices > Add a device** on the home computer.
Paste the invitation link into Switchboard on the new computer and choose **Connect**.
If a short code is available, you can type it instead.

If the app searches your network, it connects when it finds one home computer. If it finds several,
choose yours. To enter an address instead, choose **Connect by address**. On the pairing screen,
open **More ways to connect** to see this option.

To run the server here, choose **Set up this home computer**. You can skip optional settings,
accounts, phones and other computers. See [Install Switchboard](install.md).

While setup is open you can:

- Name things right in their row: this computer, each account and each other computer. A name is saved when you
  press Enter or leave the field.
- Add as many Claude Code and Codex accounts as you use. A sign-in opens the agent's own window.
  If an agent isn't on this computer yet, **Install** shows the command and runs it in a window you see.
- Go back a page with **Back**.
- Choose **Stop or undo** to review changes. You can undo some of them there.
- Quit while the server installs. It asks first. **Continue setup** keeps it running. **Stop setup and quit** ends the install. On Windows
  it can't be stopped halfway, so the app quits when it's done.

If you stop an update of the server, the one that was here before is put back, or the new one stays if it already runs. If
you stop a first install, setup stops and removes what it put in place, leaving any settings, data, keys or other files
that were already there untouched. If something could not be removed, it names what stayed and how to remove it. Run setup
again any time to start over.

To go through these questions later, open **Settings**, then **Server**, and choose **Run setup again**. What you
already set up stays as it is.

The harbor in setup shows what's done so far. Lighthouses are computers, sailboats are phones and tablets, houses are
accounts, flags are optional settings, and the ship is your first chat. If your system is set to reduce motion, or the
computer has no graphics chip that can draw it, you see still pictures instead.

Drag the picture to turn it. Drag with the right button, or hold Shift, to slide it, and scroll or pinch to zoom. After a
click on it the arrow keys turn it too, and plus and minus zoom. **Normal view**, a double click or the Home key puts it
back, and so does the next page.

## Update the app

The app looks for a new version once a day, through your home computer, and shows **Update ready** at the top of
the window. If it can't look, it tries again after five minutes, then less often. It installs nothing until you say so. See [Updates](updates.md).

## Remove the app

=== "macOS"

    Open the disk image again and double-click **Install Switchboard**. When the app is installed, the first
    screen has **Uninstall**, which lists what it removes and what it keeps before it does anything.

=== "Windows"

    Uninstall Switchboard in Windows Settings under Apps, like any other app.

=== "Linux"

    Delete the files you unpacked, or `~/.local/bin/switchboard-app` if you used the download page's line. If you
    added a menu entry, delete that too.

Removing the app doesn't remove the home computer's software or the helper on your computers. See
[Install Switchboard](install.md#uninstalling).

## iPhone {#iphone}

An iPhone app exists, with the board, terminals, History, Files, Library, usage and widgets. You can't get it
today. It isn't on the App Store or TestFlight, there is no download, and its source isn't in the public
repository. Where these docs mention the iPhone, they apply once you have the app.

The iPhone app pairs with the home computer by a device key, a key the phone makes for itself. You scan a code
once, and the iPhone finds the home computer from any network with no VPN (virtual private network). See
[Pair a phone](features/pair-a-phone.md).

**Connect by address** stays in the app, and the widgets use addresses. By address, the iPhone reaches the home
computer away from home only over a VPN, like the desktop app. See
[Install Switchboard](install.md#away-from-home).

### Set up iPhone notifications {#iphone-notifications}

Your home computer can send notifications to the iPhone app through Apple's push service. It needs an Apple Push
Notification service key from your own Apple Developer account, made for the app's bundle ID. Until the key is in
place, the app says that iPhone notifications aren't set up.

On the home computer:

1. Put the key file, `AuthKey_<key id>.p8`, in `~/.config/switchboard/apns/`.
2. Write `~/.config/switchboard/apns.json`:

    ```json
    {
      "key_id": "ABC123DEFG",
      "team": "YOUR_TEAM_ID",
      "topic": "com.example.app",
      "sandbox": true
    }
    ```

    Replace `ABC123DEFG` with the key's id, `YOUR_TEAM_ID` with your Apple team id, and `com.example.app` with the
    app's bundle ID. `sandbox` is `true` for a development build of the app, which is the default, and `false` for
    a release build. Add `"key"` to name a key file that has another name.

3. Restart the home computer's software:

    ```sh
    switchboard restart
    ```

To check the setup, open Settings > Notifications in the iPhone app. The first row says whether notifications work
and, when they don't, what is wrong: the iPhone's own switch for the app, a phone that hasn't registered, or the
key on the home computer. Select **Send a test** to get one notification on every registered phone. A fix
you make on the home computer takes effect within a minute.

Sending needs a `curl` with HTTP/2 on the home computer, and nothing else. If the key or `curl` can't be used,
the server's log says `push disabled` and why.

For what the notifications are and what they carry, see [Notifications](features/notifications.md).

## Android {#android}

There is no Android app to install: nothing on Google Play and no download. A native app is being written, and its
source isn't in the public repository.

The app being written pairs with the home computer the same way as the iPhone app, by scanning a code, typing it
or opening a link. See [Pair a phone](features/pair-a-phone.md).

## Limitations

- The standalone Linux download is for x86_64. Debian packages also support ARM64.
- The app shows nothing until it's connected to a home computer.
- By address, the app reaches the home computer only on your own network or over a VPN. A paired computer or
  phone has no such limit. See [Pair a computer](features/pair-a-computer.md).
- On a Linux desktop without `xdg-desktop-portal`, a terminal can't open a file picker, so drag files in
  instead.

## Troubleshooting

### Windows says "Windows protected your PC"

SmartScreen can stop an installer it hasn't seen often.

1. Check that you downloaded the file from the releases page.
2. Click **More info**, then **Run anyway**.

### The app says "No Switchboard server on this network"

The app searched your network and found no home computer.

1. Check that the home computer is on and on the same network. Run `switchboard status` on it.
2. Click **Search again**.
3. Click **Type an address** and enter the home computer's address.

If it still doesn't connect, see [Troubleshooting](troubleshooting.md).
