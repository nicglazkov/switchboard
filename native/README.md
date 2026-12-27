# Switchboard native

The Rust code in Switchboard: the desktop app for macOS, Windows and Linux, its installer, and the programs that
carry terminals and link computers. This page is for people who build or change that code.

- What the app does and how to use it: the [documentation](https://nicglazkov.github.io/switchboard/).
- How the programs talk to each other: [How the pieces fit](../docs/architecture.md).
- Release builds, installers, signing and updates: [Building and releasing](../docs/building.md).
- Why the apps are built on a Rust core and GPUI: [STACK.md](STACK.md).

## Layout

```
native/
  Cargo.toml            workspace, every dependency pinned here
  Cargo.lock            committed; all builds use --locked
  crates/sb-core/       models, rules, HTTP client, snapshot cache. No UI.
  crates/sb-desktop/    the GPUI app. Binary and window title: Switchboard
  crates/sb-install/    the installer and uninstaller
  crates/sb-scene/      the moving picture in setup, drawn with wgpu, and still pictures of it
  crates/sb-hub/        terminals and linked computers, next to the server
  crates/sb-node/       links a computer to the hub with one outgoing WebSocket
  crates/sb-link/       device keys, pairing and the tunnel
  crates/sb-mobile/     the same keys and tunnel for the phone apps
  packaging/            icons, Info.plist, installer art, license notices
  scripts/              build, publish and screenshot scripts
  dist/                 build outputs (not committed)
```

## Build and test

You need Rust 1.91 or newer (`rustup`).

```
cd native
cargo test --workspace --locked       # every crate's tests
cargo build --release --locked -p sb-desktop   # target/release/Switchboard(.exe)
cargo run --release -p sb-desktop
```

`Switchboard --version` prints the version and exits.

What each system needs:

- macOS: the Xcode command line tools. GPUI compiles its Metal shaders at build time with `xcrun metal`, which
  needs Xcode's Metal Toolchain component. Without it, build with `--features gpui_platform/runtime_shaders` and
  the shaders compile at first launch instead. `build-mac.sh` picks one automatically, and
  `SHADERS=precompiled|runtime` forces one. For a universal binary, build `--target aarch64-apple-darwin` and
  `--target x86_64-apple-darwin`, then `lipo`. Unpack a zipped app with Finder or `ditto -x -k`, which keep the
  signature intact.
- Windows: Visual Studio Build Tools with the C++ workload and a Windows SDK. `rc.exe` embeds the icon and
  version info through `winresource`. Release builds use the GUI subsystem, so there is no console window.
- Linux: on Ubuntu, `sudo apt install build-essential pkg-config libxkbcommon-dev libxkbcommon-x11-dev
  libwayland-dev libx11-xcb-dev libxcb1-dev libfontconfig-dev libfreetype-dev libvulkan-dev`. At runtime the app
  needs Vulkan (Mesa or a vendor driver), libxkbcommon, and X11 or Wayland. Without a GPU, Mesa's lavapipe works
  (software Vulkan).

The release scripts in `scripts/` build each platform on a computer of its own system over ssh. They read the
build hosts from `~/.config/switchboard/build-hosts.env`, outside the repository, and never launch or install
the app. See [Building and releasing](../docs/building.md).

From Linux, `scripts/cross-windows.sh` cross-compiles a debug `Switchboard.exe` for `x86_64-pc-windows-msvc` with
cargo-xwin and runs the sb-core and sb-desktop tests under Wine. It is a check, not a release: a release exe
needs `fxc.exe` (GPUI's shaders) and `rc.exe` (the icon) from the Windows SDK.

## Test without touching real chats

The app's actions POST to the server and act on real chats. Test them against a fake server, never a live one:
point `SWITCHBOARD_URL` at it and use a throwaway `SWITCHBOARD_CACHE`. `scripts/fixture-server.py` serves a
sample board, and `scripts/vm-shot.sh <out> <name>:<SB_SHOT state>:<theme>[:<w>x<h>]` takes screenshots against
it in a VM.

## Environment

| Variable | Default | Use |
| --- | --- | --- |
| `SWITCHBOARD_URL` | the servers set in Settings | servers to try, comma separated, like `http://192.0.2.10:8130,http://100.64.0.10:8130`. Point it at a fake server for testing actions |
| `SWITCHBOARD_CACHE` | see Files | where the snapshot and folder trees are saved |
| `SWITCHBOARD_OPEN` | the Claude app when installed | `browser` opens chats in the browser even when the Claude desktop app is installed |
| `SB_THEME` | the saved choice, else the system | `dark`, `light` or `system` |
| `SB_SIZE` | `1440x900` | first window size, `WxH` |
| `SB_SHOT` | none | opens a state for screenshots: `inspector`, `palette[=query]`, `new`, `new,ultra`, `archive[=rep]`, `plan`, `inspector,confirm`, `inspector,continue` |
| `SB_TIMING` | off | prints when the first frame was drawn, in ms since `main()` |
| `SB_SETTINGS` | see Files | settings file to use instead, so test runs leave your own settings untouched |
| `SB_SHOT_OUT` | none | `shots` builds only: saves the rendered frame (GPU, no screen capture) to this PNG and quits |
| `SB_DRIVE` | none | `shots` builds only: a script of keys, clicks, typing and frames (see `capture_when_ready` in view.rs) |
| `SB_AS_WINDOWS` | off | `shots` builds only: draws the Windows header (caption buttons) on any system, to check it on Linux |
| `SB_AS_CSD` | off | `shots` builds only: draws the Linux frame a window shows when the compositor draws none (window buttons, title bars, resize edges), since Xvfb has no compositor |

Servers are tried in order, so put the LAN address before the Tailscale one. A reply only counts when it comes
from a Switchboard server, so a different computer at the same address on another network is skipped.

"Open in Claude" opens a chat in the Claude desktop app when it is installed, as `claude://code/session_<id>`,
and in the browser otherwise. The app counts as installed on a Mac when Claude.app is in /Applications or
~/Applications, on Windows when the `claude:` link scheme is in the registry, and on Linux when there is an
`x-scheme-handler/claude` handler.

## Files

| | macOS | Windows | Linux |
| --- | --- | --- | --- |
| Snapshot cache | `~/Library/Caches/<desktop_id>` | `%LOCALAPPDATA%\Switchboard\cache` | `~/.cache/switchboard` |
| Settings | `~/Library/Application Support/<desktop_id>/settings.json` | `%APPDATA%\Switchboard\settings.json` | `~/.config/Switchboard/settings.json` |

`<desktop_id>` is the one in `branding.toml` at the repo root. Deleting the cache only means the next start
shows an empty board until the server answers.

## Window frames

| | Title bar and window buttons |
| --- | --- |
| macOS | The traffic lights sit on the header's tab row. |
| Windows | The header is the title bar: minimize, maximize (Snap Layouts) and close are drawn at its end and Windows handles their clicks. Other windows use the native title bar. |
| Linux, X11 or a compositor that draws frames (KDE, most wlroots ones) | The system's title bar above the app's header. |
| Linux, GNOME on Wayland (no server-side frames) | The header holds minimize, maximize or restore and close. Other windows get a slim title bar with the same buttons. Every window can be resized from its edges and corners, except the sides tiled against the screen. Right click a title bar for the window menu. |

On Windows and Linux every Cmd shortcut is Ctrl. In a terminal Ctrl+W, T, K and N belong to the program running
there, so the app takes Ctrl+Shift+W, T, K and N, and copy and paste are Ctrl+Shift+C and V (and Shift+Insert).
[Keyboard shortcuts](../docs/shortcuts.md) lists every key.

## Pinned versions

Every dependency is pinned in `native/Cargo.toml` and `Cargo.lock`, and every build uses `--locked`.

- `gpui` (crates.io `gpui-pre`), `gpui_platform` (`gpui-pre-platform`) and `gpui-base` are pinned exactly and
  must move together, because GPUI has no stable API. [STACK.md](STACK.md#upgrading-gpui) has the steps.
- `ureq` is built with no TLS: the server is plain HTTP on the LAN and over Tailscale.
- The fonts are bundled in the binary under the OFL: Instrument Sans 400 to 700 for the UI, JetBrains Mono for
  numbers and Manrope Bold for the wordmark.
- The release profile is `opt-level = 3` with fat LTO and one codegen unit, stripped. Debug symbols are kept
  outside the shipped app.

### Linux packages

Use a Debian or Ubuntu builder with dpkg-deb and the development libraries listed above.
Run `native/scripts/build-linux.sh` for amd64. For ARM use a native ARM64 builder configured
as SB_LINUX_ARM_HOST and run `SB_LINUX_ARCH=arm64 native/scripts/build-linux.sh`.
The builder checks its architecture. ARM needs its own native graphics libraries.

Install or upgrade with `sudo apt install ./Switchboard-linux-x86_64.deb` from native/dist
(use `Switchboard-linux-arm64.deb` on ARM). Remove with `sudo apt remove switchboard`.
Debian packages cover both systems, register the menu entry and icon, and give dpkg an exact
file list. There are no install or removal hooks. Separately installed services and personal
files stay. Use the archive on other distributions. Distribute packages through a trusted
channel. The script does not sign an apt repository.
