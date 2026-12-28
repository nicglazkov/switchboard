---
description: How to pair an iPhone or an Android phone with your home computer by scanning a QR code, typing a short code or opening a link, and how to leave.
---

# Pair a phone

<p class="sb-meta">Last validated: Nov 22, 2026</p>

!!! note ""
    The server installer turns on device keys after a fresh home computer links itself. Updates keep your choice. The iPhone and Android apps that pair are not released yet.

This page is for connecting the Switchboard app on a phone to your home computer, the one of your computers that
runs Switchboard itself. You scan a code on the home computer's screen once. The phone then finds the home
computer from any network, with no address and no VPN.

## How it works

A phone pairs the way a computer does. The app makes a device key, a secret that stays on the phone. A code or a
link from the home computer, good for ten minutes and for one use, puts that key on the home computer's list of
paired devices. Removing the phone from that list stops its key working at once.

The app connects directly when it can and through the relay, a small server that passes the connection along,
when it can't. On mobile data it goes through the relay with nothing to turn on first.

See [Device keys and pairing](../concepts/device-keys-and-pairing.md).

## Pair a phone with the home computer

### Prerequisites

- Keys turned on, on the home computer. See [Pair a computer](pair-a-computer.md#turn-keys-on).
- A relay set on the home computer. A phone finds the home computer through the relay named in the code's
  link. See [Run your own relay](run-your-own-relay.md).
- A build of the app that pairs. See [The apps](../apps.md#iphone).

### Get a code on the home computer

1. On the home computer, open the desktop app.
2. Open **Settings** and select **Devices**.
3. Select **Add a device**.

The page shows a code such as `K7PM-2XQ9`, a link, and the link as a QR code. All three work once, and the page
counts down the ten minutes.

Without the desktop app, run `switchboard-node code` on the home computer. It prints the same three.

### Join on the phone

A new install of the app opens on **Join your home computer**. In an app that already connects by address, open
**Settings**, select **Home computer**, then **Join your home computer**.

To scan the code:

1. Select **Turn on the camera**, and allow the camera when the phone asks.
2. Point the camera at the QR code on the home computer's screen. The app says **Looking for a code**, then
   **Found it**.

To type the code:

1. Select **Type the code instead**.
2. Enter the code in **Code or link**, or select **Paste** to paste the link.
3. Select **Join**.

The app says "Finding your home computer. This can take a few seconds." and then "Paired with example-home.
Opening the board."

You can also open the link itself on the phone, for example from a message you sent yourself. The app opens on
**Join your home computer** with the link filled in. Nothing is sent until you select **Join**.

### Check the connection

On the phone, open **Settings** and select **Home computer**. The page shows the home computer's name, and under
it one of these:

| The page says | What it means |
|---|---|
| **Direct**, with a time such as 12 ms | The phone talks straight to the home computer |
| **Through the relay** | The connection passes through the relay because no direct path exists |
| **Not connected** | The phone isn't connected to the home computer right now |

**Listed as** is the name the home computer shows for this phone in **Settings**, **Devices**. **Id** is the
start of the phone's id, and a tap copies all of it.

On the home computer, the phone appears in **Settings**, **Devices** as a **Phone** with **Connected** beside it.

## Use the app when the home computer is out of reach

A paired phone keeps the last board it saw. When the home computer doesn't answer, the app shows that board with
its age, such as **Updated 12 min ago**, and keeps trying.

A reply you send in that time waits on the phone, and the board says so: "1 reply is waiting to send to" and the
chat's name. The app sends it when the home computer answers again. A reply that waited more than a day is not
sent. The app says **Reply expired** and puts the words back in that chat's message box.

If the chat went cold while your reply waited, the app asks first and offers **Resume**, **Start fresh** and
**Not now**. See [Warm and cold](../concepts/warm-and-cold.md).

## Join another home computer

A phone is joined to one home computer at a time.

1. On the phone, open **Settings** and select **Home computer**.
2. Select **Join another home computer**.
3. Scan or type a code from the other home computer.

## Leave the home computer

1. On the phone, open **Settings** and select **Home computer**.
2. Select **Leave this home computer**, then **Leave**.

The phone forgets the home computer. The home computer still lists the phone. To take it off that list too, open
**Settings**, select **Devices** on the home computer, and select **Remove** beside the phone's name.

Removing the phone there also stops its notifications, its widgets' updates and its Live Activities. It can't
sign up for them again until you pair it again. An older app doesn't say which phone it is, so its notifications
go on until you update the app.

## Connect by address instead

**Connect by address** stays in both apps, at the bottom of **Join your home computer** and of **Settings**,
**Home computer**. It is for a home computer that doesn't use codes yet. The address works on the same network,
or over Tailscale.

## Limitations

- The apps that pair are not released yet. The iPhone app isn't on the App Store or TestFlight, and there is
  no Android app to download.
- A phone needs a relay on the home computer. A link with no relay in it can't find the home computer from a
  phone. Connect by address in that case.
- The iPhone widgets read the board from the home computer's address, so they need an address that reaches.
- Notifications don't come through the gateway. The phone apps aren't wired to it, so iPhone notifications
  need a push key on the home computer. See [The apps](../apps.md#iphone-notifications).
- A phone is joined to one home computer at a time. Joining another one replaces the first.

## Troubleshooting

See [A phone can't join or can't reach home](../troubleshooting/phone-cant-join.md).
