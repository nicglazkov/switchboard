---
description: The app or your phone connects at home and not from another network. Why, and how to reach your home computer with Tailscale or a relay.
---

# The board is out of reach away from home

<p class="sb-meta">Last validated: Nov 22, 2026</p>

The app on your laptop or phone works at home. On another network, it can't connect, or a laptop you took
with you says **Offline** on the board.

## Cause

Your home computer, the one of your computers that runs Switchboard itself, answers at an address on your home
network. That address doesn't work from another network. Switchboard has no passwords, so never forward its
ports to the internet.

## Fix

Use a VPN (virtual private network) such as [Tailscale](https://tailscale.com).

1. Install Tailscale on the home computer and on each device you take with you, signed in to the same account.
2. At home, open the app once. The home computer passes on its Tailscale address, and the app keeps it. To
   check, open **Settings**, select **Server**, then **Server addresses**.
3. Away from home, turn Tailscale on on the device, then open the app.

A laptop that runs chats needs one more step, because a computer added with a code keeps the one address it was
added with.

1. On the home computer, run `switchboard setup` and pick the Tailscale name as the address.
2. Add the laptop again with a new code. See [Add your computers](../machines.md#add-a-computer-with-a-code).

## With device keys

A key identifies your device. It still needs a way to reach home. Use Tailscale or [configure a relay](../install.md#away-from-home) for a [paired phone](../features/pair-a-phone.md) or [computer](../features/pair-a-computer.md).
