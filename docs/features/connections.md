# Connections

This choice applies to connections with device keys. It leaves existing server addresses,
firewall settings and the device key mode alone. Tailscale must already be running on each
device. Direct means Switchboard is using an IP path. Tailscale may still relay that traffic.

## When a helper accepts server addresses

With device keys off, a new server or one that lost its settings marks its addresses as provisional.
A helper with no saved addresses takes them on its first poll. A helper with addresses keeps them
until the server finishes setup or someone sets automatic sleep. Changing an unrelated preference
does not finish setup. With device keys on, the helper tries the local connection first. In mixed mode it can then try the network addresses.

## When the home computer changes ports

If you connect with a device key, keep the pairing. If you connect by address, update each address you use, including any Tailscale address.

1. On a phone, open **Connect by address**. On a desktop, open **Server addresses** in Settings.
2. Enter the same host with its new **server** port. Keep the same HTTP or HTTPS scheme.
3. Check the old and new addresses and choose **Replace**. If several addresses match, add the new one, check that it connects and remove the old one.

The home computer updates its own matching HTTP addresses, local download links and local helper connection. It leaves HTTPS addresses and addresses on unrelated ports alone. If a change stops halfway through, the server tries to finish it at startup.

A remote helper connected by hub address needs the new **hub** port and a new pairing code. See [When a port is taken](../install.md#when-a-port-is-taken) for the steps and the three port settings.

## Home API

Read `GET /api/connections` through the existing authenticated connection to the selected
home. No request body. Example response with keys on and a direct preference follows.

```json
{"ok":true,"method":"tailscale","url":null,"source":"tailscale","available":false,"active":true}
```

| Field | Meaning |
| --- | --- |
| method | `tailscale`, `same_network`, `switchboard` or `custom` |
| url | Relay URL or null for either direct method |
| source | `tailscale`, `same_network`, `none` (no setting), `home` (pairing), `settings` or `environment` |
| available | The home helper has a Switchboard relay URL compiled in. This says nothing about reachability. |
| active | A local key endpoint exists with the selected relay address. This does not mean a peer is connected. |

A missing route (404) or an unavailable helper (502) means the setting is unknown.
Keep the last choice for that home. Discard responses for a different home. Refresh on reconnect
and when opening Connections. Never switch a phone to a new relay without consent.
There is no remote write endpoint. The home helper keeps its choice in its own `node.json`.
The signed device roster includes the relay URL or no relay. It does not distinguish the
two direct preferences. The current home API does.

## Pairing

On home, `POST /api/pair_device` with `{}` returns `ok`, `link`, `code` and `expires` (Unix seconds).
The link is a secret. A short code can be null even with a configured relay. Use the link then.
For a direct connection also take the IP and port from Settings > Devices. For Tailscale
use the home computer's Tailscale IP and the same port. A short code alone cannot identify
a custom relay. Configure that URL before entering the code.

## Phone bridge

Regenerate UniFFI bindings from sb-mobile. The names below are Rust names.
Store the phone's chosen method and custom URL by `HomeInfo.id` alongside the existing
home record. Keep the key in secure storage. Do blocking calls off the UI thread.

1. Check `switchboard_relay_available()` before offering the built-in option. Create `HomeLink::new(key, data_dir, relay)`. Use the device's existing 32 key bytes and
   a directory for this home. Pass `Some("tailscale")` or `Some("same_network")` to forbid
   relay use, including URLs in links. Pass `Some("switchboard")` only after consent in
   a build with a configured relay. Pass the full HTTPS URL for a custom relay.
   `None` accepts the URL from a link or saved home. It does **not** opt out.
2. For a relay use `pair(input, name)`. For direct pairing use
   `pair_with_address(input, name, address)` with the link and a numeric socket address
   such as `192.0.2.1:41641` or `[2001:db8::1]:41641`. Both return `HomeInfo {id, name, relay}`.
   Save only on success. Choose later skips pairing.
3. Call `start(home)` to get the local ports. Use the existing gate header.
   Read `status().path` for `LinkPath::Direct`, `LinkPath::Relay` or absent. When absent,
   use `status().state` and `line`. Do not infer a route from the relay URL.
4. To change method, stop the old link with `stop()` before constructing the next one
   with the same key. Keep a direct address available first or pair again with an address.
   Turning off a relay on one device cannot stop other devices contacting it.

## Local helper only

`GET /connection` returns the same fields as the home API. `POST /relay` takes
`{"url":"tailscale"}`, `{"url":"same_network"}`, `{"url":"switchboard"}` or a relay URL.
An empty string or null explicitly disables relay use. Send JSON on loopback with no Origin.
A successful save returns the settings plus `relay` as an alias of `url`. The endpoint may still
be restarting. On an error or timeout, read the setting again before retrying.
Changing transports ends old offers. Create a new link after reconnection.

## Files

No meter or transfer limit is active. The proposed policy lives in `server/nodes.py`.
Only file bytes carried through the Switchboard relay would count, shared by all devices
in one home per UTC calendar month. Never charge direct transfers, other relays or chats.
A real meter needs relay-side accounting and reservations before that policy can be enabled.
