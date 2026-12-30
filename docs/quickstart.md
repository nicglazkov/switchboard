---
description: Set up one Mac or Windows PC, start a chat and connect a phone.
---

# Quickstart

One Mac or Windows PC is enough. Your chats run on the home computer itself.

Open the [latest release](https://github.com/nicglazkov/switchboard/releases/latest). Under **Assets**, download just one file. The version number is part of its name.

- **Mac** (macOS 11 or later): Open `Switchboard-<version>.dmg` and double-click **Install Switchboard**.
- **Windows** (64-bit): Open `Switchboard-Setup-<version>.exe`. The installer is unsigned. If you see **Windows protected your PC**, check that the file came from the release above. Only then click **More info**, then **Run anyway**.
  If Edge says “isn't commonly downloaded” for the installer from this release, hover over it and choose **...**, **Keep**, the arrow beside **Delete**, then **Keep anyway**.

**Already have a home computer?** Stay on **Connect to your home computer**. On the home computer, open **Settings > Devices > Add a device** and click **Copy link**. Paste it on the second computer and click **Connect**. [Finish connecting](machines.md).

## Start your first chat

Click **Take the tour**, then **Skip the tour**. Click **Choose later**, then **Install**. When installation finishes, check **Open Switchboard when I finish** and click **Open Switchboard**.

1. Click **Set up this home computer**, then **Check this Mac** or **Check this PC**.
2. Click **Review server setup**. Set **Start at login** to **On** so the board comes back when you sign in. Click **Install and start server**.
3. If Windows asks for network access, allow private networks only on trusted Wi-Fi. Click **Choose how to connect**, then **Choose later**. Leave optional settings off and click **Next** until you can choose **Save with all settings off**.
4. Beside Claude Code or Codex, click **Install** if needed. Follow the prompts in the tab that opens. Choose **Sign in** or **Add account and sign in** and finish signing in.
5. Click **Continue to phones**, **Skip phones and tablets**, then **Skip other computers**. You can pair a phone after your first chat.
6. Click **New chat**. Pick this computer, a folder and the agent you signed in to. Type “What files are in this folder?” and click **Start**. Choose **Review setup**, then **Open the board**. Open the chat to see the reply.
7. If you have the [iPhone app](apps.md#iphone), put both devices on the same Wi-Fi. Open **Settings > Devices > Add a device** on the computer. Scan the QR code in Switchboard on your iPhone. You don't need to enter an address or set up a relay. [Pair a phone](features/pair-a-phone.md).

Keep the home computer awake and signed in. You don't need a relay at home. Away from home, use [Tailscale or a relay](install.md#away-from-home).

## If you get stuck

- **Connect by address** is a separate option for older setups. Use a device invitation for a new Mac or PC.
- Already on the board? Open **Settings > Computers**, select this computer and click **Install & sign in**. Then choose **New chat** on the board.
- During connection setup, **Choose later** keeps the current setting.
- If you left server startup off, on a Mac open Terminal and run `~/.local/bin/switchboard start`. For Windows see [After a restart](troubleshooting.md#after-a-restart).
- [Trouble signing in or starting a chat](chats.md#your-first-chat-with-each-agent) · [Other problems](troubleshooting.md)

## Next steps

[Add a second computer](machines.md) · [Linux and manual installation](install.md#run-the-installer)
