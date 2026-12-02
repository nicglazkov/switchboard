---
description: A Windows PC went offline after its helper was updated, and switchboard-node.exe is gone. Windows Defender removed it. How to put it back.
---

# Windows Defender removed the helper

<p class="sb-meta">Last validated: Nov 23, 2026</p>

A Windows PC went offline right after its helper, the small program that reports its chats, was updated.
`switchboard-node.exe` is missing from `%LOCALAPPDATA%\Switchboard`, and Windows Security shows a threat it
removed.

## Cause

A helper older than version 0.8.19 sets up its logon task again each time it updates on Windows. Windows
Defender can take that for malware and remove the helper, which leaves the PC offline. From 0.8.19 on, an update
only swaps the program.

## Fix

1. Update your home computer, the one of your computers that runs Switchboard itself, so that it hands out a
   helper of version 0.8.19 or newer. In the app, open **Settings**, select **Server**, then **Update server**.
2. On the PC, open Windows Security, select **Virus & threat protection**, then **Protection history**. If
   `switchboard-node.exe` is listed, allow it.
3. Add the PC again with a new code. See [Add your computers](../machines.md#add-a-computer-with-a-code).
4. On the PC, run `switchboard-node status` to check that it is linked.
