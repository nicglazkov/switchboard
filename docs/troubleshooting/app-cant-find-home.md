---
description: The app says No Switchboard server on this network, or can't connect to the address you typed. What to check on the home computer and the network.
---

# The app can't find the home computer

If this is your first computer, choose **Set up this home computer** and follow [Quickstart](../quickstart.md).

## Check an existing home

1. Wake the home computer and sign in. Open Switchboard there. If the board doesn't load, see [After a restart](../troubleshooting.md#after-a-restart).
2. Connect both devices to the same home network. Avoid guest Wi-Fi. Try **Search again** if it appears.
3. For a phone, [scan a fresh invitation](../features/pair-a-phone.md). For another desktop, [connect the app](../apps.md#connect-it-to-your-home-computer).

## Check the firewall

On Windows, allow Switchboard on your trusted private network. Setup doesn't change the firewall.
For direct pairing, use the UDP port shown in **Settings > Devices** under **This computer's address**.
For access by address, the default TCP ports are 8130 for the board, 8131 for helper downloads and 8132 for computer links and terminals.
Use the ports chosen during setup if they differ. A manual install without the hub uses only the first two TCP ports.
Never forward these ports to the internet.

If the app works at home but not elsewhere, see [The board is out of reach away from home](away-from-home.md).
