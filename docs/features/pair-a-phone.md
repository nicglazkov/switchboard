---
description: How to pair an iPhone or an Android phone with your home computer by scanning a QR code, typing a short code or opening a link, and how to leave.
---

# Pair a phone

Check [iPhone availability](../apps.md#iphone) or [Android availability](../apps.md#android) first.
You can use Switchboard on your computer without a phone.

## Pair a phone with the home computer

1. Keep the computer awake. Connect both devices to the same trusted Wi-Fi.
2. On the computer, open **Settings > Devices > Add a device**. Leave the invitation open.
3. On the phone, open Switchboard. Start on **Join your home computer**.
4. Tap **Allow camera** on iPhone or **Turn on the camera** on Android if asked. Allow access and scan the QR code in Switchboard. Your board opens on the phone.

On the same Wi-Fi, scanning is enough. You don't need to type an address or set up a relay.
If the phone can't reach home, [check the invitation](../troubleshooting/phone-cant-join.md#the-app-says-that-link-has-no-relay-in-it).

If the phone already connects by address, open **Settings > Home computer > Join your home computer** first.
If the computer doesn't offer pairing, [check device keys](pair-a-computer.md#turn-keys-on).

### If you can't scan

On the computer, select **Copy link**. On the phone, tap **Type code** on iPhone or **Type the code instead** on Android.
Paste the full invitation into **Code or link** and tap **Join**. The invitation works once for ten minutes. Keep it private.

A short code needs a relay. Without one, use the link or scan the QR code.
Away from home, use [Tailscale or a relay](../install.md#away-from-home). A device key alone can't connect two networks.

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
3. Follow [the pairing steps](#pair-a-phone-with-the-home-computer) for the other computer.

## Leave the home computer

1. On the phone, open **Settings** and select **Home computer**.
2. Select **Leave this home computer**, then **Leave**.

The phone forgets the home computer. The home computer still lists the phone. To take it off that list too, open
**Settings**, select **Devices** on the home computer, and select **Remove** beside the phone's name.

Removing the phone there also stops its notifications, its widgets' updates and its Live Activities. It can't
sign up for them again until you pair it again. An older app doesn't say which phone it is, so its notifications
go on until you update the app.

## Connect by address instead

On a trusted private network, tap **Connect by address** at the bottom of **Join your home computer**.
Select the computer under **On this network**. This opens the board without pairing. It requires a home that accepts connections by address.

## Limitations

- The iPhone widgets read the board from the home computer's address, so they need an address that reaches.
- Notifications don't come through the gateway. The phone apps aren't wired to it, so iPhone notifications
  need a push key on the home computer. See [The apps](../apps.md#iphone-notifications).
- A phone is joined to one home computer at a time. Joining another one replaces the first.

## Troubleshooting

See [A phone can't join or can't reach home](../troubleshooting/phone-cant-join.md).
