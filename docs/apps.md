---
description: How to get, connect, update and remove the Switchboard desktop app for macOS, Windows and Linux, and where the iPhone and Android apps stand.
---

# The apps

One Mac or Windows PC is enough. Your chats run on the home computer itself.

Open the [latest release](https://github.com/nicglazkov/switchboard/releases/latest). Under **Assets**, download just one file. The version number is part of its name.

- **Mac** (macOS 11 or later): Open `Switchboard-<version>.dmg` and double-click **Install Switchboard**.
- **Windows** (64-bit): Open `Switchboard-Setup-<version>.exe`. The installer is unsigned. If you see **Windows protected your PC**, check that the file came from the release above. Only then click **More info**, then **Run anyway**.

Click **Take the tour**, then **Skip the tour**. Click **Choose later**, then **Install**. When installation finishes, check **Open Switchboard when I finish** and click **Open Switchboard**.

- On your first computer, click **Set up this home computer**. Follow the [Quickstart](quickstart.md) to install an agent, start a chat and pair your phone.
- On a second computer, stay on **Connect to your home computer** and [use an invitation](#connect-it-to-your-home-computer).

## Get the desktop app

### Linux

Use x86_64 Linux with a Vulkan driver, libxkbcommon and X11 or Wayland.

Unpack `Switchboard-linux-x86_64.tar.gz` and run `Switchboard` from the folder. The archive also holds a
`.desktop` file and an icon for your launcher, the license notices and the server kit.

The plain `Switchboard-linux-x86_64` download is the app alone. Make it runnable first:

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

On the home computer, open **Settings > Devices > Add a device** and click **Copy link**.
On the second computer, paste the link into **Connect to your home computer** and click **Connect**.
Switchboard installs the chat helper. If asked, copy **This computer's address** from the invitation, paste it into **Home computer's address** and click **Connect** again.
See [Add a second computer](machines.md) for short codes and sign-in.

To review or undo changes during setup, choose **Stop or undo**. To revisit setup later, open **Settings > Server > Run setup again**.

## Update the app

The app looks for a new version once a day, through your home computer, and shows **Update ready** at the top of
the window. If it can't look, it tries again after five minutes, then less often. It installs nothing until you say so. See [Updates](updates.md).

## Remove the app

=== "macOS"

    Open the disk image again and double-click **Install Switchboard**. When the app is installed, the first
    screen has **Review uninstall options**, which lists what it removes and what it keeps before it does anything.

=== "Windows"

    If this PC runs your home server and you want to remove it too, first use **Settings > Server > Remove home server** in Switchboard. Then uninstall Switchboard in Windows Settings under Apps.

=== "Linux"

    Delete the files you unpacked, or `~/.local/bin/switchboard-app` if you used the download page's line. If you
    added a menu entry, delete that too.

Removing the app doesn't remove the home computer's software or the helper on your computers. See
[Install Switchboard](install.md#uninstalling).

## iPhone {#iphone}

There is no public iPhone download yet. The pairing steps apply if you already have the app.

The iPhone app pairs with the home computer by a device key, a key the phone makes for itself. For access away from home, choose a connection that works on both networks. See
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

See [Pair a phone](features/pair-a-phone.md) for Android connection options.

## Limitations

- The standalone Linux download is for x86_64. Debian packages also support ARM64.
- The app shows nothing until it's connected to a home computer.
- Away from home, use [Tailscale or a relay](install.md#away-from-home).
- On a Linux desktop without `xdg-desktop-portal`, a terminal can't open a file picker, so drag files in
  instead.

## Troubleshooting

### Windows says "Windows protected your PC"

SmartScreen can stop an installer it hasn't seen often.

1. Check that you downloaded the file from the releases page.
2. Click **More info**, then **Run anyway**.

### The app says "No Switchboard server on this network"

For a first install, choose **Set up this home computer**. For an existing home, see [The app cannot find home](troubleshooting/app-cant-find-home.md).
