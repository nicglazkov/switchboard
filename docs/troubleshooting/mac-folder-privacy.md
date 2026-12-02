---
description: A chat on a Mac doesn't open and the app says macOS isn't letting Switchboard into a folder such as ~/Desktop. Turn the folder on for the helper in System Settings.
---

# macOS isn't letting Switchboard into a folder

<p class="sb-meta">Last validated: Dec 2, 2026</p>

You start a chat on a Mac, wake one up or pick **Start fresh**, and the app says:

> macOS isn't letting Switchboard into ~/Desktop. On this Mac, open System Settings > Privacy & Security > Files
> and Folders and turn it on for switchboard-node, then try again.

The folder can also be `~/Documents`, `~/Downloads` or iCloud Drive.

## Cause

macOS asks before a program may read the Desktop, Documents and Downloads folders and iCloud Drive, and it
remembers the answer for each program. A chat can only start in a folder that the helper on that Mac is allowed
to read. The helper is the small program that reports the Mac's chats to the home computer and starts new ones.

Switchboard checks the folder before it starts a chat. When the part of the helper that starts chats can't read
the folder, Switchboard replaces that part by itself and tries again. You see this message only when nothing on
the Mac is allowed into the folder.

## Fix

1. On the Mac, open System Settings, select **Privacy & Security**, then **Files and Folders**.
2. Find the program the message names. It is `switchboard-node`, or the app that runs Claude Code, such as your
   terminal.
3. Turn on the switch for the folder the message names.
4. Try again from the app. A message you typed for **Start fresh** is kept and goes with the next try.

Versions before 0.9.11 showed Claude Code's own text here, "Can't read the current directory (EPERM)", and
didn't replace the part that starts chats. If you see that text, update the Mac's helper. See
[Updates](../updates.md).
