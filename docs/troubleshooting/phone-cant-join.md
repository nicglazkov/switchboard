---
description: The phone app can't join the home computer with a code, or a paired phone says Can't reach home. What each message means and how to fix it.
---

# A phone can't join or can't reach home

Check [phone app availability](../apps.md#iphone). For first setup, follow [Pair a phone](../features/pair-a-phone.md).

## The phone can't join

### The camera doesn't scan

Allow camera access in the phone's settings or [paste the invitation link](../features/pair-a-phone.md#if-you-cant-scan).

### The phone can't reach home or says the link has no relay {#the-app-says-that-link-has-no-relay-in-it}

Check that both devices are on the same Wi-Fi and Switchboard has local network access. Open **Settings > Devices > Add a device** on the computer and scan the new code. A current invitation includes the home computer's network addresses. If either app is older, update it and try again.

If the phone still can't connect, keep the invitation open.

- On iPhone, enter **This computer's address** from the invitation in **Home IP address and port (IP:port)** under **Connection**. Include the colon and port, then tap **Join**.
- On Android, the join screen has no manual address field. On trusted home Wi-Fi, [Connect by address](../features/pair-a-phone.md#connect-by-address-instead) can open the board without pairing if the home computer accepts connections by address.

### The code didn't match, or has expired

The app says "That code didn't match. Check it against the one on your home computer and try again." or "That
code has expired or was already used. On your home computer, choose Add a device to get a new one."

A code works once, for ten minutes, and five wrong tries end it. On the home computer, select **Add a device**
again and follow [Pair a phone](../features/pair-a-phone.md).

### The phone doesn't find the home computer

The app says "Couldn't reach your home computer. Check that it is on and online, then try again. If the code
keeps failing, paste the link instead."

1. Check that the home computer is on and online.
2. Check that the phone is on your home Wi-Fi. Guest networks can block connections between devices. Check [firewall access](app-cant-find-home.md).
3. Get a new code and try again.

## A paired phone can't reach home

The app shows the last board it saw, with its age, and keeps trying on its own. To see why, open **Settings** and
select **Home computer**.

| The page says | Cause | Fix |
|---|---|---|
| **Can't reach home: it isn't answering.** | The home computer is off, asleep or offline | Check that the home computer is on and online. The phone keeps trying |
| **Can't reach home: the relay isn't answering.** | The phone can't reach the relay | Check that the home computer is on and online. If it is, check the relay. See [Run your own relay](../features/run-your-own-relay.md#check-that-it-works) |
| **Can't reach home: it no longer lists this phone.** | The phone was removed on the home computer | On the home computer, select **Add a device**, and join again on the phone with the new code |
| **Can't reach home: no relay is set and it isn't on this network.** | The phone paired without a relay and has left the home network | Return to home Wi-Fi or [set up Tailscale or a relay](../install.md#away-from-home) |

A reply you send in that time waits on the phone for up to a day. See
[Pair a phone](../features/pair-a-phone.md#use-the-app-when-the-home-computer-is-out-of-reach).
