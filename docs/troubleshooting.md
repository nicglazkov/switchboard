---
description: Find the fix for a Switchboard problem by its symptom, from an installer that stops to a computer that goes offline, a chat that turns cold or a board you can't reach.
---

# Troubleshooting

## Start here

- [First install on a Mac or Windows PC](quickstart.md)
- [Windows protected your PC](apps.md#windows-says-windows-protected-your-pc)
- [The app can't find the home computer](troubleshooting/app-cant-find-home.md)
- [A phone can't join](troubleshooting/phone-cant-join.md)

## After a restart

Sign in on the home computer and open Switchboard. **Start at login** in server setup starts the server when you sign in.
It defaults to on for a new Windows home and off on Mac. Opening the desktop app at login is a separate choice.

If you left the server off, start it once:

- On Mac, press Command + Space, type **Terminal** and press Return. Paste `~/.local/bin/switchboard start` and press Return.
- On Windows, open Start, type **PowerShell** and open **Windows PowerShell**. Paste the following line and press Enter.

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "$env:LOCALAPPDATA\Switchboard\switchboard.ps1" start
```

To check the server, replace `start` with `status`. For recent messages, use `logs`.

## Installing

- [The installer stops with a message](troubleshooting/installer-stops.md)
- [A code is wrong or has expired](troubleshooting/code-wrong-or-expired.md)
- [Switchboard isn't running after a restart](troubleshooting/not-running-after-restart.md)
- [Windows says "Windows protected your PC"](apps.md#windows-says-windows-protected-your-pc)

## Connecting

- [The app can't find the home computer](troubleshooting/app-cant-find-home.md)
- [The board is out of reach away from home](troubleshooting/away-from-home.md)
- [Settings are back to defaults after a power cut](troubleshooting/settings-reset-after-power-cut.md)

## Computers

- [A computer is offline or missing](troubleshooting/computer-offline.md)
- [A Mac goes offline after its helper updates](troubleshooting/mac-offline-after-update.md)
- [Windows Defender removed the helper](troubleshooting/windows-defender-removed-helper.md)
- [A Windows computer doesn't come back after a restart](troubleshooting/windows-after-restart.md)
- [The home computer refuses a computer](troubleshooting/hub-refused-computer.md)

## Chats

- [A chat says cold sooner than you expect](troubleshooting/chat-cold-too-soon.md)
- [macOS isn't letting Switchboard into a folder](troubleshooting/mac-folder-privacy.md)
- [A message was held](features/cold-chat-guard.md#troubleshooting)
- [A chat can't be answered from the board](features/answer-from-the-board.md#troubleshooting)
- [A new chat doesn't start](features/start-a-chat.md#troubleshooting)
- [Every message is blocked by the hard limit](features/daily-budget.md#troubleshooting)

## The app

- [The board](board.md#troubleshooting)
- [Terminals](terminals.md#troubleshooting)
- [Files](features/files.md#troubleshooting)
- [History](features/history.md#troubleshooting)
- [Notifications](features/notifications.md#troubleshooting)
- [Usage](usage.md#troubleshooting)
- [Updates](updates.md#troubleshooting)
- [The apps](apps.md#troubleshooting)

## Device keys

!!! note ""
    A device key lets a paired computer or phone find the home computer from any network. Device keys are off
    until you turn them on.

- [Pair a computer](features/pair-a-computer.md#troubleshooting)
- [A phone can't join or can't reach home](troubleshooting/phone-cant-join.md)
- [Run your own relay](features/run-your-own-relay.md#troubleshooting)

## Still stuck

Open **About Switchboard**, select **Copy diagnostics and logs**, and open an issue with what it copied. See
[Get help](support.md).
