---
description: Switchboard on the home computer is not running after a restart or after you log out. The cause on Linux, on Windows and without systemd.
---

# Switchboard isn't running after a restart

On Mac or Windows, sign in on the home computer. If **Start at login** was off during server setup, follow [After a restart](../troubleshooting.md#after-a-restart) to start it manually.

## Linux

Turn lingering on once, so your services keep running while you are logged out:

```sh
sudo loginctl enable-linger $USER
```

Without systemd, start Switchboard by hand after each restart:

```sh
switchboard start
```

On a computer you added, start the helper the same way:

```sh
~/.local/bin/switchboard-node run &
```
