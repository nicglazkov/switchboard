---
description: A Windows computer stays offline after a restart or a power cut until someone signs in. Why, and how to get back to the chats that were running.
---

# A Windows computer doesn't come back after a restart

<p class="sb-meta">Last validated: Nov 23, 2026</p>

A Windows PC restarted, after an update or a power cut, and it stays **Offline** on the board. A chat that was
open in a tab keeps its tab, and the tab says the chat was open before the PC restarted.

## Cause

On Windows, the helper, the small program that reports the PC's chats to your home computer, is a logon task
named `SwitchboardNode`. It starts when someone signs in to Windows, not when the PC starts. A PC that waits at
the sign-in screen is on, but its helper isn't running.

## Fix

1. Sign in to Windows on the PC. The helper starts, and the PC shows on the board within a minute.
2. Open the tab of a chat that was running when the PC restarted, and type. The chat wakes up where it was, and
   costs nothing until you send a message.

If the PC is signed in and still offline, see [A computer is offline or missing](computer-offline.md).
