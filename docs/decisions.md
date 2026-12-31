---
description: For developers. The judgment calls made while building Switchboard, one line each with its date, newest last.
---

# Decisions

<p class="sb-meta">Last validated: Dec 1, 2026</p>

One line per judgment call, newest last. Older history lives with the private working copy.

- 2026-10-16: The public repository starts with a fresh history; the private working copy is never pushed to it.
- 2026-10-16: Every export to the public repository passes `scripts/public/leakscan.py` with a private term list kept outside the repo, and CI runs the scan on files and history.
- 2026-10-16: License is MIT, held by "Switchboard contributors" so no personal name is in the file. (Replaced on 2026-10-17, see below.)
- 2026-10-16: Bundle ids keep their existing prefix so installed apps, caches and keychain items carry over; it lives only in `branding.toml`.
- 2026-10-16: User-facing text calls `agent/sb.py` "the helper" and the server "the server", introduced as "one computer that stays on"; code names stay as they are.
- 2026-10-16: macOS and Windows CI jobs run only by hand while the repository is private, to save runner minutes, and on every push once it is public.
- 2026-10-16: Example machines in tests and docs are Studio, Laptop, Tower, NAS, Lab and Office; example addresses are 192.0.2.x, with 10.0.0.x and 100.64.0.x only where a test needs a LAN or tailnet shape.
- 2026-10-16: Everything that sends chat text to Claude on its own (ask card summaries, chat names, Auto's machine pick) is a server setting, off for a new server; handoff and thread summaries stay as they are because the user starts them and sees a cost first.
- 2026-10-16: The helper's changes to the user's own Claude setup (the subagent rule in CLAUDE.md, Explore.md, CLAUDE_CODE_AUTO_COMPACT_WINDOW) are server settings too, off for a new server; turning one off takes back only what Switchboard added, tracked in setup.json beside sb.py.
- 2026-10-16: A server that already has state (anything in its state folder, or a fleet.json) turns all six settings on once, recorded as "opt-in-2026-10" in prefs.json, so existing installs keep working as before.
- 2026-10-16: A helper upgraded before the server has sent the settings leaves the three Claude setup changes as they are; an older install's exact copies of them count as Switchboard's, so turning them off later removes them.
- 2026-10-16: The subagent rule is now written between marker comments in CLAUDE.md, so it can be found and removed without touching lines the user wrote; the bare line older installs wrote is still recognized.
- 2026-10-16: With Claude picks off, Auto picks by its existing rules and says so (`"ai": false`) instead of refusing, since the rules already pick well enough to start a task.
- 2026-10-16: The Claude folder suggestion is the home folder on every system; no folder name is special, and Settings lists the folders that exist.
- 2026-10-16: Work started from the home folder still runs in ~/Desktop/Claude when that folder exists (home_standin), because moving it would split existing chats' memory; only the suggestion changed.
- 2026-10-16: The server's CSP no longer allows Google Fonts; no page loads them.
- 2026-10-16: `native/rustfmt.toml` is `max_width = 120` with `use_small_heuristics = "Max"`. Measured `cargo fmt` changed lines: defaults 24,824, 120 alone 18,639, 120 + Max 10,585. Wider limits keep lowering it (150: 6,138, 200: 4,918) with no sweet spot, so 120, the width most of the code already keeps to, wins.
- 2026-10-16: Four functions keep 8 arguments under `#[allow(clippy::too_many_arguments)]` with a reason each (a job constructor, two GPUI row builders, a probe tool); an argument struct would only repeat the fields.
- 2026-10-16: `switchboard-hub` waits for SIGTERM only on Unix, so the workspace builds on the Windows CI runner; on Windows it stops on Ctrl+C as before.
- 2026-10-16: The update list is signed with ed25519-dalek 2.2.0 (added, pinned, std only), because neither it nor ring was in Cargo.lock; base64 0.22.1 was already there.
- 2026-10-16: Releases are signed with OpenSSL 3 on the computer that publishes, so the private key never goes to the publish host; the publish host keeps latest.json byte for byte and only checks it against the files.
- 2026-10-16: The server's GET /api/app passes latest.json on as text with its signature (`feed`) and keeps the parsed `latest` for apps from before signing, so they can still update to a signed release.
- 2026-10-16: A newer offer must not go back in semantic version and must have a later build id; a rebuild of the same version is offered, an older version with a later build is not.
- 2026-10-16: A new build counts as healthy after 20 seconds of running or a clean quit; one that starts a second time without that gets the old build put back, and its build is not offered again.
- 2026-10-16: Before the swap the new build is run once with --version, so a build that can't start on this computer never replaces the old one.
- 2026-10-16: SB_UPDATE_FEED must be http://, since the app's HTTP client has no TLS; the signature is what makes the list trustworthy.
- 2026-10-16: Updates have their own Settings page (Settings > Updates) with the off notice next to Check now and a link to how a build gets updates, rather than a line in About.
- 2026-10-16: Desktop controls: a switch for every on/off setting, `seg_btn` for 2 to 4 short choices, a dropdown (`ui::choice`) for 5 or more and for machine filters past 4 machines. The New sheet's machine row stays a wrapping picker because it shows each machine's online lamp, and the terminal scheme grid stays a swatch picker because the choice is visual.
- 2026-10-16: Palette section heads are 34 px tall, the same as its rows, so the palette can be a `uniform_list` that draws only what is on screen.
- 2026-10-16: The details panel docks beside the board when the five columns still fit next to it, and floats over the board when they do not. Its docked width (320 to 640 px) is a local app setting (`inspector_w`), not a server pref, since it depends on the screen.
- 2026-10-16: The "Picked by rules" note shows when the `ai_auto_machine` pref is off, because the New sheet's live preview always asks for a rules-only pick and so never says which picker the real run will use.
- 2026-10-16: The menu bar and file pickers stay native: macOS users expect the system menu bar (and its shortcuts and Services), and the system pickers keep sandbox access grants and accessibility. Menus, dialogs, toasts and the in-window title row are drawn by the app.
- 2026-10-16: On macOS the window keeps the native traffic lights over a transparent title bar (`appears_transparent`, as Zed does); GPUI supports it cleanly. Linux keeps server-side decorations.
- 2026-10-16: iPhone push setup shows as a not-set-up card on Settings > Notifications and as a short line in Settings > AI and your Claude setup, both naming `~/.config/switchboard/apns.json` and linking the install guide.
- 2026-10-16: Tab and Shift+Tab move focus between buttons only on the board page with no text field active and in Settings, so terminals and text fields keep their own Tab.
- 2026-10-16: The app's logger is a small one written in sb-desktop (src/logs.rs), not env_logger or a log-file crate: none is in Cargo.lock, and rotation plus env_logger-style filtering is under 200 lines.
- 2026-10-16: The Linux log folder is `$XDG_STATE_HOME/switchboard/logs` (lowercase, like the old panic.log place) and the Windows one `%LOCALAPPDATA%\Switchboard\logs`; the old panic.log files are left where they are.
- 2026-10-16: Crash files are `crash-<local time>.txt` and the 10 newest are kept, so a crash loop cannot fill the disk.
- 2026-10-16: Copy diagnostics leaves out the server address that Copy version info has, since diagnostics are meant to be pasted into public bug reports.
- 2026-10-16: Release builds keep line tables only (`debug = "line-tables-only"`): enough for function, file and line, and much faster to link with fat LTO than full debug info.
- 2026-10-16: The crash note prints the backtrace in full form with raw addresses plus the executable's load address, because a stripped build's frames have no names and ASLR moves the base each run.
- 2026-10-16: `SB_PANIC_TEST=1` makes the app crash right after it starts, to check a build against its symbols.
- 2026-10-16: License notices come from cargo-about over all four shipping targets. MPL-2.0 (cbindgen, dwrote, option-ext) and bzip2-1.0.6 (libbz2-rs-sys) are accepted along with the permissive licenses; nothing is GPL, LGPL, AGPL, SSPL or unknown.
- 2026-10-16: About > Open source licenses opens the notices file shipped beside the app, and falls back to a built-in copy written to the temp folder, so a dev build or the bare Linux binary can still show it. No in-app viewer: there is no shared scrollbar yet.
- 2026-10-16: switchboard-hub and switchboard-node get no log rotation: they only print to stderr. The node's LaunchAgent log (~/Library/Logs/switchboard-node.log) still grows without a limit; that is launchd's file, left for later.
- 2026-10-16: sb-core/build.rs also looks for branding.toml inside native/, and build-linux.sh and build-windows.sh now send it, because the build hosts only get native/ and the Mac build stopped on the missing file.
- 2026-10-16: leakscan skips the private term list, emails, em dashes and filler words in THIRD-PARTY-NOTICES.txt only, because other projects' license texts must be shipped word for word; addresses, home folders and keys are still checked there.
- 2026-10-16: The Mac installer is its own small GPUI crate (`sb-install`) that copies the app's color tokens from `sb-desktop/src/theme.rs` with a comment pointing there, instead of depending on `sb-desktop`, so it builds in seconds and stays small.
- 2026-10-16: The DMG's Finder layout is written into `.DS_Store` with the `ds_store` and `mac_alias` Python packages in a throwaway venv on the build Mac, because Finder scripting needs a logged-in user and permission prompts.
- 2026-10-16: "Open at login" is a LaunchAgent plist running `open -a` on the app, written but not loaded at install (loading it would start the app); it takes effect at the next login and needs no helper app or admin rights.
- 2026-10-16: "Add to the Dock" edits `com.apple.dock` with `defaults export/import` and restarts the Dock, and only when HOME is the account's real home folder, so a test with a throwaway HOME can never touch the real Dock or login items.
- 2026-10-16: The installer clears the quarantine flag on the copy it makes, so the first launch runs from its folder instead of a translocated read-only copy; the user already chose to run the installer from the same download.
- 2026-10-16: Installing the same version again is allowed and called a reinstall (it repairs a damaged copy); only an older version over a newer one is refused.
- 2026-10-16: The options screen shows whenever there is no first-run record, even on an update, so people who installed before the installer existed get asked once too.
- 2026-10-16: The DMG background is light in both appearances; Finder draws icon labels in black on it either way, and a dark image would make them unreadable.
- 2026-10-16: `branding.toml [dmg]` moved to a 660 by 460 window with the app and Applications on one row and a new `installer_x`/`installer_y` slot under them; nothing else read the old values.
- 2026-10-16: The uninstaller removes only the app's own files from `~/Library/Logs/Switchboard` (`panic.log`, `Switchboard.log` and its 5 rotations, `crash-*.txt`), because the server's LaunchAgents log to the same folder and the uninstaller never touches the server.
- 2026-10-16: The tour uses real frames of the app against the fixture server, rendered by the Linux shot scripts and stored in `native/packaging/tour/`, so they are reproducible and show no one's real chats.
- 2026-10-17: Windows exes link the C runtime statically (`native/.cargo/config.toml`, `+crt-static` for the MSVC targets), so the installer never has to check for or fetch the Visual C++ Redistributable; `windows-build.ps1` fails a build whose exes import `vcruntime140.dll` or `msvcp140.dll`.
- 2026-10-17: The Windows download is one `Switchboard-Setup-<version>.exe`: the installer exe with the app's files appended (`sb-install/src/pack.rs`), not an MSI or a self-extracting zip, so the same GPUI screens and flow as the Mac run with no other tool. The reader finds the files before an Authenticode signature, so signing later needs no change.
- 2026-10-17: The Windows install is per user with no admin rights: `%LOCALAPPDATA%\Programs\Switchboard` and HKCU only, the same place and registry hive per-user installers of other apps use, so the Mac rule "never ask for an admin password" holds.
- 2026-10-17: The uninstaller stays in the app's folder as `Uninstall Switchboard.exe` (the plain installer, nothing attached). Opening it means uninstalling that copy. To remove its own folder it leaves that folder, deletes everything else in it, then moves its exe to the temp folder and leaves a hidden `cmd` (CREATE_NO_WINDOW) that waits two seconds and deletes it (#348: until 2026-12-25 it moved its exe first, so a removal that failed left a Settings entry that opened nothing).
- 2026-10-17: A running Switchboard is found by its exe's path inside the install folder and asked to quit by posting WM_CLOSE to its windows, the same as clicking close; TerminateProcess only after the user agrees (or `--force-quit`).
- 2026-10-17: The installer reads the installed and the new version from the exe's version resource and never runs either exe, so checking a copy can never open the app's window.
- 2026-10-17: Windows offers a desktop shortcut and "Open at login" (an HKCU Run value) as its two choices, both off; the Start menu shortcut and the Settings > Apps entry are always made, because Windows has no other way to find or uninstall a per-user app. They are rewritten on every update, the choices only on the first install.
- 2026-10-17: `SB_INSTALL_TEST_ROOT` and `SB_INSTALL_TEST_REG` move every folder and registry key the Windows backend touches into a throwaway folder and a `HKCU\Software\SwitchboardTest-*` key. They must be set together and the key must have that prefix, so a test can never write the real Uninstall or Run keys by mistake.
- 2026-10-17: The graphics check creates a Direct3D 11 device the way GPUI does. With only Windows' basic driver the welcome screen says the app will draw slowly; with none the installer shows a message box saying which driver to install, and `--quiet` still works.
- 2026-10-17: `sb-desktop` calls `set_app_identity` on Windows with the app's desktop id, because GPUI only shows Windows notifications for an app with an AppUserModelID; the Start menu shortcut carries the same id.
- 2026-10-17: The uninstaller removes only the app's own files from `%LOCALAPPDATA%\Switchboard\logs`, as on the Mac, because the Windows server writes `server.log` and `downloads.log` to the same folder; the folder goes only when it is empty.
- 2026-10-17: The hub now waits up to two seconds for a node's answering close before dropping the link socket, because Windows reset the connection before the node read why it was closed (the unpair test failed 2 runs in 6 there).
- 2026-10-17: `sb-hub/tests/relay.rs` runs on Unix only: its fake ssh is a shell script, which Windows cannot start.
- 2026-10-17: The installer is a window program on Windows (no console flashes up when it is opened); `--quiet`, `--help` and `--version` attach to the console they were started from. PowerShell waits for it and sets `$LASTEXITCODE` only when its output is piped or captured, which the docs show.
- 2026-10-17: The installer's Windows icon is the app icon with an accent download badge, drawn by `installer_art.py` from `branding.toml`, with a heavier arrow at 16 to 32 px.
- 2026-10-17: Uninstall labels changed for both systems: shortcuts and the Settings > Apps entry are their own lines, and "Caches and saved window state" became "Caches, logs and saved window state", since logs were already removed.
- 2026-10-17: Uninstalling deletes first-run.json even when settings are kept, because the login item, Dock icon and shortcuts it recorded are removed; a later install asks the choices again, still once.
- 2026-10-17: Public commits carry no Co-Authored-By line from now on; the two earlier ones keep theirs (history is not rewritten).
- 2026-10-17: Mac notarizing can use a saved notarytool profile (SB_NOTARY_PROFILE) instead of an API key's ids and path, so the build host's settings hold only a profile name; the signing identity is given by certificate hash so the right one of two same-named Developer IDs is used.
- 2026-10-17: The license is GNU AGPL-3.0-only instead of MIT, so no one can sell or host a closed copy; every dependency (MIT, Apache-2.0, MPL-2.0, BSD, Zlib, OFL) can be used in an AGPL program.
- 2026-10-17: Signed Mac builds run in the build Mac's logged-in session (started with `open`), because an ssh session can't use the login keychain; this needs no extra keychain or a stored password.
- 2026-10-17: The server's addresses ride in the existing `/api/summary` reply (and the summary inside `/api/sessions`) as `addresses`, so the app learns them from the probe and the poll it already makes, with no new request.
- 2026-10-17: The saved list stays `servers` as plain strings, with what the app knows about each address in a separate `server_notes` map, so a settings file from this build still opens in an older one.
- 2026-10-17: The server lists only addresses its own Host check would accept, and only those it listens on when `bind` names specific ones, so the app is never told an address that would refuse it.
- 2026-10-17: The `.local` name is listed whenever the server has a LAN address, whether or not Bonjour announcing works there; a name that does not resolve just fails its probe.
- 2026-10-17: The app keeps 12 addresses at most; typed ones never count against being dropped, so a user who typed more keeps them all.
- 2026-10-17: A learned address is dropped only after failing for 21 days while another address worked and the server stopped listing it, so a laptop that was off for weeks, or a LAN address the server still has, is never dropped.
- 2026-10-17: Removing a learned address hides it from learning until the user types it, or it would come back on the next poll.
- 2026-10-17: The address that worked last is tried first, even when a LAN one also answers; the race already gives the LAN only a short wait, and the order flips as soon as another one is used.
- 2026-10-17: A probe that answered but lost the race clears that address's failure but is not marked as used, so two working addresses do not trade places every poll.
- 2026-10-17: With `SWITCHBOARD_URL` set the app does not touch the saved list unless `SB_SETTINGS` gives the run its own settings file, so pointing a dev build at a test server never adds its addresses to the user's settings.
- 2026-10-17: The upgrade seed marks the last server as learned (it was not typed) with the cache's fetch time as when it last worked, so it is tried first and can still go stale later.
- 2026-10-17: Every terminal tab is one fixed width (240 px) whatever its title, hover buttons or the number of tabs; a tab that grew under the pointer could slide out from under it and flicker. The title shortens with an ellipsis, the machine name never does, and many tabs scroll sideways.
- 2026-10-19: Before a chat starts in a folder, the helper gives that folder its own trust entry when the nearest folder above it with an answer was trusted (a worktree inside a trusted project), because a background launch does not go by a parent's answer; a folder or parent that said no is never changed.
- 2026-10-19: A local terminal reuses the chat terminal's tab and view, with the PTY behind the same channels the hub's WebSocket uses, instead of a second terminal view; the parts that only mean something for a chat (flags, Continue on, claude attach, uploads, typing "exit" to leave) are off for it.
- 2026-10-19: Cmd+T (Ctrl+Shift+T on Windows and Linux) now opens a shell on this computer, and finding a chat to open in a terminal moved to Cmd+O (Ctrl+Shift+O), which nothing used and reads as "open"; the menus, the palette and the "+" menu show the new keys.
- 2026-10-19: "+" keeps opening the chat menu it always did, since the app is about Claude chats; the chevron joined to it opens the same menu with the shells on this computer first, so a terminal is one click further, not in the way.
- 2026-10-19: Local terminals are not saved with the tabs for the next launch: a shell's state (its folder, what ran in it) cannot come back, and an empty shell reopening by itself would be noise.
- 2026-10-19: A shell that exits with code 0 closes its tab, as in any terminal; another code keeps the tab with the last output and Restart.
- 2026-10-19: Closing a local terminal asks first only when the PTY's foreground process is not the shell (an editor, a build); on Windows ConPTY cannot tell, so it closes without asking there.
- 2026-10-19: On Windows and Linux, Ctrl+O and Ctrl+B in a terminal go to the program (readline uses both); the app takes them with Shift there, and Ctrl+Shift+B now opens History too.
- 2026-10-19: The tab row's arrows move it one tab width (245 px) per click with a short ease, repeat every 170 ms after a 400 ms hold, are dimmed at their end and hidden when nothing overflows; clicking a tab, even the one showing, brings it fully into sight again.
- 2026-10-19: On the iPhone the open chat fills the screen and the board is a sidebar from the left edge, as in Claude's app; a tap on a chat opens it at once, and its details moved to the row's swipe and long press.
- 2026-10-19: iPhone tabs: at most 8 (opening a ninth closes the one used longest ago), and the 4 used last stay connected while the app is in front; the rest hang up and keep their screen.
- 2026-10-19: The iPhone's tab strip shows only with two or more tabs, so one chat gets the whole height.
- 2026-10-19: A sideways swipe on the chat's title switches tabs; the terminal itself takes no sideways swipe, because it scrolls, selects and sends wheel events.
- 2026-10-19: The sidebar closes by a tap or a swipe on the strip of chat beside it, or its button, not by a swipe on the list, because rows keep their swipe actions.
- 2026-10-19: The edge swipe does nothing while a sheet is up; the sheet's own swipe wins.
- 2026-10-19: A notification or link to a chat (route `.session`) opens it as a tab; its details sheet only when the list no longer has it.
- 2026-10-19: The phone keeps each tab's last screen (the visible rows, not scrollback) in Caches, at most 40 chats and 512 KB each, so a tab shows it at once while it connects.
- 2026-10-19: The phone fetches terminal tickets ahead for the 3 chats most likely to be opened (starred, needs you, working, warm) when it connects and when the sidebar opens; a ticket is used within 40 s or dropped.
- 2026-10-19: With no tab open at launch, the sidebar opens by itself.
- 2026-10-19: Opening a chat from a sheet no longer waits 420 ms for the sheet to go: tabs sit under sheets, so the sheet closes and the tab is already there.
- 2026-10-19: A tab kept connected behind the front one never takes focus, so it never resizes the chat on another screen; only the tab in front does.
- 2026-10-19: A message typed before the tab is live waits on the tab and goes in when it connects, with Edit to take it back.
- 2026-10-19: The terminal stays at the bottom unless a finger moved it, so a reset or a new size from the hub no longer shows "1 line up".
- 2026-10-19: The iPhone status bar follows what is behind it: while a chat fills the screen the window takes the terminal's light or dark (only the status bar, menus and keyboard follow it), with the sidebar or no chat it is the app's own, and sheets always ask for the app's own look.
- 2026-10-19: The key row scrolls with an 18 pt fade on the side that has more keys, and the compose and key rows share a 10 pt side margin.
- 2026-10-19: An empty terminal (connecting, not running, cannot connect) shows no cursor until something is drawn.
- 2026-10-19: Notarizing names the keychain that holds the notarytool profile (login, or SB_NOTARY_KEYCHAIN), because notarytool otherwise reads only the default keychain, which other build tools on the same Mac can change.
- 2026-10-19: On the iPhone, opening a chat that is not running brings it back in place behind its tab (the plain resume of the same chat), followed in the tab instead of a job sheet, with no Resume button or progress screen; the title says "starting" and a message typed meanwhile waits. The desktop app still asks first with Resume and open.
- 2026-10-19: The phone tells a home-folder chat ("/Users/you", "/home/you", "/root", "C:\Users\you") from the list and offers Start fresh instead of trying a resume the machine would refuse; any other refusal comes back as one inline line with Try Again and Start Fresh.
- 2026-10-19: Resume from a chat's details or row with "Open in a Terminal When Ready" on now opens its tab the same way instead of the job sheet; a resume that stays in the list (Stopped today) still follows the job.
- 2026-10-19: The server asks the machine about a job every second for its first 20 s, then every 3 s as before, so an app waiting to open a resumed chat does not also wait out the slower poll.
- 2026-10-19: The tab in front when the iPhone app launches or comes back to the foreground counts as opened, so its stopped chat comes back by itself with no Resume button (a plain resume with no message costs no tokens); tabs behind it still wait until switched to, a failed one keeps Try Again instead of retrying on every return, and closing the front tab counts as switching to the one that takes its place.
- 2026-10-19: Chats and the file browser reach the whole home folder, not just the Claude folder, unless Settings turns "Anywhere in home" off for a computer. The server could already move the Claude folder anywhere in home, so an app gains nothing it could not do before.
- 2026-10-19: Folders outside home (another drive, /Volumes, D:\) are added only at the computer itself (`sb.py places add`). The server's poll can turn roaming off but can never add a place, so a phone can never widen what a computer shares.
- 2026-10-19: Apps name folders as `~/...` or `@place/...`, never as full paths, so the helper checks every folder the same way and an old app that only knows root-relative folders keeps working.
- 2026-10-19: Dot folders, ~/Library and AppData stay private even with roaming on (keys, tokens, mail, browser data); iCloud Drive is the one folder let out of ~/Library.
- 2026-10-19: Outside the Claude folder Claude starts only in a folder it was already let into, or after the user says yes in the app (409 need: trust, then trust: true). Inside the Claude folder nothing changes and no question is asked. A no from before is asked again, never overridden silently.
- 2026-10-19: A folder macOS keeps the helper out of (Files and Folders) shows as blocked with the steps to allow it, instead of as an empty folder.
- 2026-10-19: Names of existing files and folders may use any characters (Résumé & notes, com~apple~CloudDocs) in the browser; a folder made from an app still takes the plain-name rule.

## 2026-10-19: one push per held message, and a setting for each kind

"Old session held" pushes kept arriving with no clear source. The server log showed most came on Oct 11 and 12, from task
notifications held before injected prompts were let through; since then, every hold was a real typed message, but
a held chat could push again every two minutes as more messages went in, and the server never forgot a hold. Now
a held chat pushes once until it is answered, then not again for 30 minutes; a hold lapses when the chat moves on
or after six hours; agent messages with a plain line before the tag and subagent prompts are never held; pushes
carry a collapse id per chat and a thread per kind; and each kind can be turned off. Quiet hours were left out:
iOS Focus already does that, per device and better.

## 2026-10-19: the daily budget gives way near the reset

Chats were told the user was over a 14% daily budget with 45% of the week left and the reset under a day away,
usage that could never be spent in time. The daily budget and the hard daily limit now count as reached only past
the larger of the setting and the room left (what was left at the start of today, shared over the days left). The
5-hour cap is unchanged: it guards a different limit. The hard limit gives way too, since stopping chats to save
usage that will expire unused protects nothing.


## 2026-10-19: files, history and first run, as built

- Trust is asked up front (a folder check when a folder is picked) and again if the server answers 409 at start.
  The words: "Let Claude work in <folder>?", what yes allows, and a note when it was refused before.
- On the Mac a blocked place reads "Locked", an unplugged one "Missing"; `~` reads "Home". Roam off and a missing
  place are told apart from the helper's own error text.
- `/api/prefs` keeps `notify` as the stored `{kind: bool}` and lists the kinds with their words as `notify_kinds`,
  so the list never hides the stored values.
- The iPhone keeps its existing Title Case labels; new text is sentence case.
- First run on the Mac searches for 3 seconds, connects by itself when exactly one server answers, and lets the
  user pick among several. The resolver's own silent Bonjour pick is off in the desktop app.
- "Run the server on this computer": a laptop is a warning that needs "Use this laptop anyway", never a stop;
  another server on the network is a warning; one already running here is a stop with "Connect to it". Power
  settings are never changed; the Energy pane is opened instead. Python counts only when it is already usable, so
  Apple's command line tools prompt never appears by surprise.
- The terminal installer keeps its piped output byte for byte (the Mac app reads its `== ` lines) and only dresses
  up a real terminal. The one-line install needs a published server kit; no address is made up until there is one.
- No machine addresses, user names or home paths live in the repo. Scripts read them from the hosts file
  (`native/scripts/hosts.sh`): `SB_HELPER_HOSTS` lists the machines that run the helper, `SB_LAB_BIND` the lab's
  addresses, and `SB_SERVER_TS_URL` the server on Tailscale. The Android app gets its server addresses at build
  time and generates its cleartext network config from them. The design lab works out the live app from its own
  address. Fixtures use documentation addresses (192.0.2.x, 100.64.0.x).
- 2026-11-21: The server checks the address each request comes from, not only its `Host`: loopback, RFC 1918, link-local, 100.64.0.0/10, IPv6 ULA and link-local are let in by default, written out as networks because Python's `is_private` also takes documentation and benchmark ranges. `peers` in server.json adds networks and `["any"]` turns the check off; the default bind stays every address, so no existing setup changes.
- 2026-11-21: One way to read a store (`durable.load`): absent, ok, recovered from `.bak`, or broken. A broken file is renamed `.bad-<time>` (three kept), never overwritten by something the server does by itself, and only a save the user makes starts it again. Each store names its own closed state instead of its defaults: server.json loopback only, fleet.json `roam` off, prefs.json no opt-in migration and no auto-stop, keep/tabs no auto-stop. The stores in features.py and budget.py are all user saves or data the server gathers again, so their writers always force. `GET /api/server` carries the list as `stores`; `Library.broken` was not in any API before and is added there too. The apps show nothing yet.
- 2026-11-21: For the stores read with `keep` (server.json, fleet.json, prefs.json, the spend and week files) the `.bak` is made to match the file on every good load, not only when there is none. A copy made once went stale: someone who tightened server.json by hand and later made a typo got the older, wider file back.
- 2026-11-21: A store that is there and will not open (EACCES, EMFILE, a Windows sharing violation) is not damage. `durable.load` reads it again twice (0.05 s, 0.2 s; only the first time, so a store that stays shut does not slow every read), then answers from `.bak` without putting anything aside or writing the copy back. It is `recovered` with nothing kept, and the mark goes when the file opens again. `broken` only when the copy is no good either.
- 2026-11-21: A `.bak` must not keep what the user took out. For fleet.json, devices.json, widget_tokens.json (`durable.put(fresh=True)`) and the helper's secrets.json the copy is written after the save, from the new file, as a file of its own, so a removed machine, push token or secret (or a replaced secret) is in neither. If that copy cannot be made the old one is deleted. The other stores keep "the file before its last change": nothing in them is a grant. A fleet.json read from its copy has `roam` forced off and saved that way, as the broken path does, since a hand edit that turned it off may be what was lost.
- 2026-11-21: In the helper, damage is what a file holds (not JSON, wrong shape), never a failed open. `_jsafe` leaves a file it could not open where it is, hands back `{}` and remembers the path (`_unopened`) until the next read works; `_jput(keep=True)` and the secrets save refuse a remembered path, so nothing made from that `{}` is written. A rename or a secret change fails with "try again"; housekeeping (dropping, carrying and flushing names, marks) skips the pass. No retry and no read of `.bak` here, unlike the server: every one of these runs again soon.
- 2026-11-21: The helper has its own small copy of the safe read (`_jsafe`, `_jput(keep=True)`), because sb.py is copied alone to each machine. Same names on disk (`.bak`, `.bad-<time>`, three kept), but no "broken, refuse to write": its processes are short and its writers are things the user just did. Only the read-change-write files use it (names, replaced and dismissed marks, the library index, the secrets file). Readers on the hot path (`_jdict`) only check the shape and never move a file. flags.json stays a plain cache.
- 2026-11-21: `POST /api/server/update` refuses when the server cannot read its own version, since the step-back check has nothing to compare with. The server still does not check the release signature itself: it has no public key and no Ed25519 in the standard library (the apps hold the key and check `latest.json.sig`; the server only passes it on). The kit's SHA-256 comes from the client, so a caller on your network can still pick any official release at or above the current one. Checking the signature on the server needs the key shipped in the kit and a verifier, and is left for later.
- 2026-11-21: Calls to the hub and from the helper to the server use an opener with no proxies. GitHub calls keep the proxy. Tool output is decoded as UTF-8 with stray bytes replaced, except the Windows tools (`schtasks`, `whoami`), which answer in the console's code page.
- 2026-11-21: A node the hub turned down (401) or that another node replaced no longer waits for good. It asks
  again after 5 minutes, then twice as long each time up to 30, and at once when it is paired again. A replaced
  node holds back while another node on the same computer has the link (a lock on `node.lock` next to
  `node.json`), so two nodes there never take the link from each other in turns.
- 2026-11-21: The hub keeps the list of linked machines as it was before the last change (`nodes.json.bak`) and
  starts from that copy when `nodes.json` does not read, instead of with no machines. A machine that is removed
  is taken out of the copy too, so falling back never links it again; one paired since the copy pairs again.
- 2026-11-21: The hub's limit of 16 terminals counts chats with a terminal open, not the devices looking at them.
  Views have a limit of their own, four for each terminal allowed (64), set with `SWITCHBOARD_HUB_MAX_VIEWERS`;
  `SWITCHBOARD_HUB_MAX` still sets the terminals, and the views follow it.
- 2026-11-21: `switchboard-node uninstall` does not tell the hub: the computer stays listed, offline, until it is
  removed in Settings, Machines. The app's uninstaller keeps the node unless the user also removes their data,
  since the node is what links the computer, not part of the app; the server's uninstall removes it only when
  node.json names that same machine as its hub.
- 2026-11-21: A node replaced three times in a row, without an hour on the link in between, stops taking the link
  back until it is paired again or restarted: that is another computer with the same token, which the lock file
  cannot see, and the two would otherwise trade the link for ever. A turned-down token is still asked about.
- 2026-11-21: A request still running when a node's link ends gets ten seconds to finish before its sb.py is
  stopped, and the next link does not wait for it: stopped at once, a hub restart could catch a verb between two
  steps (library_put between removing a tool's folder and putting the new one in place, a relaunch after it took
  the carried message and before it queued the job).
- 2026-11-21: switchboard-node uninstall on a Mac and on Linux removes the files first and stops the node last, and
  prints each line as it goes: run from a terminal the node opened, stopping the node ends the uninstaller too.
  Windows still stops the node first, since it cannot delete a program that is running.
- 2026-12-01: Opening and closing chats is Switchboard's job, not the user's. A finished chat is stopped 30 minutes
  after its cache goes cold (the wait used to be 6 hours after its last message, and never under 2): by then a
  reply re-reads the whole chat whether it is running or not, so keeping it up buys nothing. Every app brings a
  stopped chat back by itself when it is opened or replied to, since a plain resume costs no tokens. What still
  never stops by itself: a chat with anything running under it, one that asked a question, one about to wake
  itself, one with a scheduled task, a starred or kept one, and one open in a tab.
- 2026-12-01: The owner's six rules for what stops by itself (0.9.6). One: a tab in an app no longer keeps a chat
  up, only a terminal attached to it does. Two: a chat that asked something and went cold is stopped too; its
  computer saves the question first, the stopped row keeps showing it, and a resume is told it. Three: a chat held
  only by a leftover command is stopped after `cmd_stop_h` hours (24 by default) once a small model on its
  computer finds the command not in use; any doubt counts as in use, and the model is asked at most once a day
  for each chat. Four: a chat that says it is working is stopped after a day in which nothing was written and no
  process of it used the processor. Five: a leftover process that Claude started is cleaned up without a click
  and hidden unless `show_claude_procs` is on; one that a person started outside Switchboard is named as that and
  never stopped without a click, and the helper refuses it unless the request says a person asked. Six: a chat
  with a scheduled task is never stopped; once a day a small model reads what the task did, and the user gets
  one notification when they are needed.
- 2026-12-01: The two model checks have one switch, **Check before stopping** (`ai_stop_check`). It is on for a
  server that already lets Claude read chat text for something else, and off for a new server and for one with
  every such setting off, because it sends command lines and messages to Claude. When it is off, a chat with a
  leftover command or a scheduled task is left running.
- 2026-12-01: An older helper is asked exactly what it was asked before. The server sends the new stop
  parameters only to a computer that says it saves stop notes, so a chat that asked something or looks stuck
  stays up there.
- 2026-12-01: A scheduled task holds its chat until the chat deletes the task. The daily look never releases
  the chat: when the model finds the tasks finished, the user is told and decides. A wrong release would stop
  the chat and drop the task for good. What the model reads gives raw times and says "may" where the helper
  only guesses, such as a task that may have expired or a chat that may have been restarted. The look runs
  whether **Stop idle chats** is on or off, because it stops nothing.
- 2026-12-01: A leftover process counts as Claude's own only on proof: it names itself as a Claude Code
  background helper, it has the exact option `--bg-pty-host` or `--bg-spare`, its environment has the mark
  Switchboard sets for its own runs, or it has every option of Switchboard's own headless run. Any other
  process, such as `claude -p` from a person, a LaunchAgent, a systemd unit or Task Scheduler, is the user's
  and is never stopped without a click. A process under such a one is judged the same. Options count only when
  the helper read the real argument list, because a word of a prompt can look like an option in a line of text.
  One of Claude's own is left while it or anything under it uses the processor, or when that can't be read.
- 2026-12-01: Claude Code reports a chat as busy, and often as blocked, for as long as a background shell runs
  under it. A busy chat whose turn is over with nothing replying is therefore a chat held by a leftover
  command (`reason: command`), never a stalled one. It waits `cmd_stop_h` from its last message. The blocked
  state alone is no question there; a real question is saved first. The stalled rule leaves any chat with a
  shell under it, and counts a missing processor reading as unknown.
- 2026-12-01: The verdict on a leftover command belongs to the set of commands it looked at, by process id and
  start time. Output written during the wait means in use with no model call. A "not in use" older than an hour
  is acted on only after the processor is sampled again. The model is asked once a day for each chat at most.
- 2026-12-01: When a stop returns no note for a chat that had asked, the server keeps the question from the
  row it had before the stop. A note is dropped when a resume, fresh start, handoff, move or relaunch of that
  chat finishes.
- 2026-12-02: The details panel always floats over the board's right side and never docks beside it (this
  replaces the 2026-10-16 docking rule). The board is laid out for the whole window, so opening, closing or
  resizing the panel moves no column. A selected card under the panel is brought out by scrolling the whole
  board sideways.
- 2026-12-16: Accounts (#91). Each Claude Code account other than the default one is a folder named by
  `CLAUDE_CONFIG_DIR`, registered in `SB_HOME/accounts.json`. The default account sets no variable, so a
  computer with no registry runs exactly as before. Every call to Claude Code, every read of a Claude folder and
  every trust write goes through the account in effect: the one a job, chat or terminal belongs to, else the one
  the process was started under, else the default. A hook, the status line and the MCP server learn their account
  from the `CLAUDE_CONFIG_DIR` Claude Code started them with.
- 2026-12-16: Nothing picks or changes an account because of usage or limits. A start uses the account it names,
  else the folder's tied account, else the default one. Auto picks a machine among those that have the account,
  never an account. run_on and continue_on keep the calling chat's account unless told otherwise.
- 2026-12-16: Switchboard never reads, copies, stores or sends Claude Code's credentials, `oauthAccount` or
  keychain items. Signed in or not comes from `claude auth status --json`, of which only `loggedIn` and
  `authMethod` are kept. Sign in and sign out run Claude Code's own `claude auth login` or `logout` in a terminal
  the apps open: the helper hands out a one-use token that the server mints a terminal ticket with, in place of a
  background id. An API key the user types goes only into the OS keychain under Switchboard's own service and
  reaches Claude Code as `ANTHROPIC_API_KEY` in the launch environment.
- 2026-12-16: Each account has its own limits, week history (`week_history.<id>.json`), usage report, budget
  (`budget.<id>.json`) and hard limit. A stored file says whose it is; a file from before accounts says nothing
  and is the default account's. An account with the same id on several machines is one account. A hard limit
  stops only its own account's chats, and only on machines whose helper can stop one account alone.
- 2026-12-16: A list of what runs is known only when every account's `claude agents` answered. When one did not,
  the answer holds what the others said and every destructive step refuses, as with one account. The orphan
  reaper protects every account's background service and workers (each has its own roster), and does not judge
  background helpers when any account's roster cannot be read.
- 2026-12-16: Codex CLI adapter (#94). (`~/.codex` is the Default account since 2026-12-26.) Each Codex account is a folder Switchboard makes (`~/.codex-<id>`, used as
  `CODEX_HOME`), never the user's own `~/.codex`. Its `config.toml` gets `cli_auth_credentials_store = "file"`, so
  accounts never share a keychain item, and Switchboard never opens the sign-in file. Signed in or not comes from
  the exit code of `codex login status`. An API-key account gets a provider in its `config.toml` whose
  `env_key` is `OPENAI_API_KEY`, filled from the OS keychain by the run wrapper when the chat starts, so the key is
  never on a command line, in tmux or in a file. Switchboard's parts of `config.toml` are found by key, not by the
  marker comments: Codex rewrites the file when it trusts a hook or folder, and its tables can land between them.
- 2026-12-16: Codex chats run in tmux on Switchboard's own socket and config (`SB_HOME/codex/tmux.sock`, no
  prefix key, no status bar), one session `sb-<run>` per start or resume. The 20-hex run id is the chat's
  background id, so the hub's terminal attaches with the same `term <id>` call as Claude Code. Codex runs with
  `--no-daemon` so the chat lives in that terminal and not in Codex's shared background server. Windows is not
  supported yet. A Codex chat is never stopped by the idle cleanup.
- 2026-12-16: Codex hooks (SessionStart, UserPromptSubmit, Stop, PermissionRequest, Interrupt, SessionEnd) go in
  each Codex account's `hooks.json` and call `sb.py codex-hook`. Codex runs a user hook only once its command's hash
  is trusted, so Switchboard trusts its own hooks, and only those, through app-server (`hooks/list` then
  `config/batchWrite` of `hooks.state`), the way Codex's /hooks screen does. A folder a chat starts in is trusted
  in the account's config the same way (`projects.<repo root>.trust_level`), after the usual consent for folders
  outside the Claude folder. The Stop hook always prints a JSON object, which Codex requires. Codex fires
  SessionStart at the first message, so a chat with no message yet has no row.
- 2026-12-16: Switchboard's MCP server is not added to Codex. Its tools (run_on, continue_on, check, usage) assume
  a Claude Code chat: they find the calling chat by its Claude Code process and session files. (Changed 2026-12-25.)
- 2026-12-25: Codex chats that Switchboard starts get four of its tools: machines, start_chat, tell_chat and check (#627).
  They come as `-c mcp_servers.switchboard...` options on that run, like Claude in Chrome, and not from config.toml.
  The option names the run, so the server knows which chat calls, and nothing is left behind in a config file. The
  other tools are about Claude Code: its handoffs, settings, plan and plugin library. run_on starts chats with the other
  computer's own permissions, which can be wider than a Codex sandbox.
- 2026-12-25: A sub-chat gets its parent's permissions of that moment, mapped to the other agent's closest mode that
  allows no more. Codex can't let edits through and still ask before commands, so accept-edits becomes read-only there.
  Before every message the server compares again: what runs without asking (now, and with the options it starts again
  with), and each launch limit on its own.
- 2026-12-25: Rules another agent can't follow are for the person to decide, as a question in Needs you (#627). Refusing
  would have made "start a Codex chat" useless for anyone with a deny rule. The yes or no counts for that chat and that
  agent until the rules change. The same question covers a folder outside the parent's. A message to a sub-chat that may do
  more than its parent is asked about each time. The helper sends the rules' text, never a file's contents. What it can't
  read counts as rules.
- 2026-12-25: No deny rule is translated for Codex or Antigravity. Codex has permission profiles that can deny a path, but
  its docs say they don't combine with `sandbox_mode` or `-s` (any config that sets it turns them off without a word),
  can't extend full access, and look patterns up once at the start on Linux and Windows. They don't say if an approved command can still
  read a denied path. So nothing we could write is certain to mean the same. `agy acp` takes no settings file, and its deny
  rules live in the person's own one, which we don't change. Look again when Codex calls profiles stable.
- 2026-12-29: For you is a private reminder list (#652). A chat can use `user_todo` to add a reminder.
  It cannot read the list or learn what the person did. Apps save changes through a separate route so an older server
  cannot add them to a message. Reminders stay with their source chat when a new chat carries it on.
- 2026-12-25: A finished reply is searched for requests with fixed words only, no model (#652). It takes a list under a heading
  like "What I need from you" and sentences that start with "Please run" and the like. It skips anything with an "if", quotes,
  code, tables, how-tos and questions. Chat messages never tick an item.
  It stops at a letter ("Hi Sam,"), skips a sub-chat's reply, and adds nothing to a list of five or more,
  so the agent has room for its own items.
- 2026-12-25: A chat Switchboard starts may use `user_todo` without a question first (#652). It only changes Switchboard's own
  list, and nothing that starts or writes to a chat is allowed this way. Claude Code gets the one tool as an allow rule in
  `--settings`, where the person's deny and ask rules go first. Codex gets `tools.user_todo.approval_mode` as an option of
  that run. There an option would beat the person's config.toml, so it's left out when that says anything about our server.
  Nothing is written to a settings file. A Claude Code that is a `.cmd` file can't take the rule, so it asks as before.
  Antigravity has no setting per tool that we can pass, so its keeper answers that one question with "allow once" (#699). It
  reads the person's rules first, because the question doesn't say if one of them caused it. An ask or deny rule that could
  mean this tool wins, and so does anything there that Switchboard doesn't know. A name with a random part for our server
  would have kept a project's own "switchboard" out too, but then the person's rules for `mcp(switchboard/...)` stop working,
  and Antigravity keeps a folder for each server name.
- 2026-12-25: Codex chats now get Switchboard's tools also while `chat_starts` is off, without the two that start and tell chats.
- 2026-12-16: Codex usage comes from two places. app-server's `account/rateLimits/read` (asked in the background,
  one account at a time, as for Claude Code) gives the report: `rateLimits` and `rateLimitsByLimitId`, each with
  `primary` and `secondary` windows of `usedPercent`, `windowDurationMins` and `resetsAt` (unix seconds), plus
  `credits` and `planType`. Each reply's `token_count` event in the rollout carries the same windows in
  snake_case (`used_percent`, `window_minutes`, `resets_at`), and the Stop hook keeps the last one. A window of
  24 hours or less is the 5-hour one, a longer one is the week. A plan with a week and no short window is marked
  `no_five_hour` so the apps can say "Not on this plan". Only the plan type is kept from `account/read`, never
  the email.
- 2026-12-16: Silk Compute preset (#96). A Silk account is a Claude Code account (its own `CLAUDE_CONFIG_DIR`)
  whose `settings.json` is written the way Silk's Claude Code page sets it up: `ANTHROPIC_BASE_URL`,
  `ANTHROPIC_DEFAULT_MODEL` and the Fable, Opus, Sonnet, Haiku and small fast slots, Silk's context and output
  sizes, and `modelPicker` with Silk's models. The key is not in that file or the environment: `apiKeyHelper` runs
  `sb.py key-helper <id>`, which prints it from the OS keychain each time Claude Code asks. Switchboard's own
  `claude -p` runs read no settings (`--setting-sources ''`), so they pass the same helper with `--settings`, and
  the base URL and model slots also go in the launch environment. We checked on Claude Code 2.1.351 against a local
  stand-in that both reach the API with the key and that a run without the helper sends nothing. Launches drop
  `ANTHROPIC_API_KEY`, `ANTHROPIC_AUTH_TOKEN`, `ANTHROPIC_UNIX_SOCKET` and `CLAUDE_CODE_API_KEY_FILE_DESCRIPTOR`,
  as Silk's own launcher does. The same code takes any Anthropic-compatible API (preset `custom`, with a base URL
  and models); Silk is the one built-in preset.
- 2026-12-16: A Silk account is signed in when a key is kept and `GET /models` answers 200 with it; that answer
  also fills its model picker. Its usage is `GET /v1/balance`: `balance`, `currency`, `plan_remaining`,
  `resets_at` and, only when Silk sends a whole allowance, `plan_used_pct`. It has no 5-hour window or week, so it
  is `metered`: the agent never reports plan limits for it, the server's `limits` for it are empty whatever a
  machine sends, and its budget never blocks or stops chats. Model names shown are Silk's own from its page, else
  the id as given.
- 2026-12-16: Models always follow what upstream reports, so a new model, family, id format or effort level needs
  no change in Switchboard. Claude Code: the picker's aliases are the ones its help names plus its model catalog's
  `provider_alias_targets` (a retired family drops out), each model's `runtime.effort_levels` and
  `runtime.default_effort` come from the catalog, and the server and agent take any model name or effort a
  machine's Claude Code reports (help, catalog, `availableModels`) for `--model`, `--fallback-model` and
  `--effort`. The built-in aliases and effort list only stand in before any machine has sent a catalog. Codex: the
  account's app-server `model/list` (every page, hidden models left out), kept per account, asked with the usage
  refresh and at least hourly; a start takes any model or effort it listed. Silk Compute and other endpoints:
  `GET /models` is the picker, labels are read from the id (provider tags such as "uncensored" are dropped), and
  the account's slots are reconciled with it. A slot the user did not set moves up to the newest model of its
  family (same words and sizes, higher numbers); a slot whose model is gone gets the closest one listed (same
  family, else same maker and most shared words, else the first listed), and the change shows in the account's
  `models_note` for a week. A slot the user set is `pinned` and only moves when its model is gone. The Silk ids in
  the code are a first-run stand-in until `/models` answers.
- 2026-12-18: Codex is looked for on PATH, in fixed folders, then under Node version managers (nvm, fnm, mise, asdf,
  nodenv, n), newest Node first. The helper runs without the shell setup that puts those on PATH, and the system
  Node can be too old for Codex's launcher, so the folder Codex was found in goes first on PATH. A Codex chat
  (start, resume or fork) on an account known to be signed out is refused with a message to sign in, after asking
  `codex login status` again so a fresh sign-in is never refused.
- 2026-12-26: Before a chat starts, the agent's own status command (`claude auth status`, `codex login status`,
  `agy login --status`) is asked right then, for at most 8 seconds. An answer that was kept is up to ten minutes old,
  and a switch that trusted it stopped a working chat for one that said "Not logged in". Signed out refuses the start.
  No answer refuses a switch, because the old chat would be stopped, but not a new chat, where nothing is lost. A "no"
  from Claude Code on a Mac whose keychain is locked for the helper counts as no answer. Antigravity is only asked where
  no password prompt can come up. Where it can't say, a switch opens an empty chat with it first, which it refuses
  when signed out, and only then stops the old one. The new chat goes on in that empty one. When no new chat starts
  after all, it stays in agy's list: deleting it could take words the person wrote there since. With a locked keychain or keyring it doesn't try, because a
  window could come up with nobody there, and refuses the switch. For a new chat what was seen last counts, as before.
- 2026-12-18: Shared context between Claude Code and Codex (`setup_shared_context`). Each chat's SessionStart hook
  adds the other agent's instructions, memory and skill list as additionalContext, read from disk at that moment.
  Linking or copying files into `$CODEX_HOME/skills` was tried first: Codex 0.179 skips a linked skill folder or a
  linked `SKILL.md`, and copies go stale. Claude Code's own AGENTS.md option did not load anything in 2.1.352
  under `claude -p`. Hooks work in both, change no file, and turn off cleanly. MCP servers are not shared because
  their settings hold keys. The setting starts off on every server, including ones that ran before, since a Codex
  chat sends Claude instructions and memory to OpenAI.
- 2026-12-18: Claude in Chrome for Codex chats. Claude Code serves its browser tools over stdio
  (`claude --claude-in-chrome-mcp`), and that server works outside Claude Code when run in the user's own session
  (it needs Claude Code's sign-in from the keychain, so not over ssh). A Codex chat started with `chrome` gets it as
  an MCP server through `-c mcp_servers.claude_in_chrome.*` on that run's command line, so the account's
  config.toml stays as it was. The New sheet's existing Claude in Chrome switch drives it for both agents.
- 2026-12-24: A question stays in Needs you until someone answers it, dismisses it or it's a day old, even after the
  chat goes cold. This replaces the rule from December 1, which dropped the questions people missed while away. Built
  the same day (#157). Cold is said beside the question, with what the answer costs. A chat that Switchboard put to
  sleep follows the same rule by the age of its question.
- 2026-12-24: An app that is paired sends its device id with every push token, and removing the device deletes its
  tokens (#160). The server also checks the paired list before each push, because a device can be removed on the
  command line without the server. An error or an empty list never counts as a removal, since a node that couldn't
  read its list used to answer with an empty one. So the last phone, removed on the command line, keeps its tokens
  until another device is paired or it's removed in Settings. A removed phone may still reach the server by address, so its id and tokens are
  remembered (as hashes) and refused until it is paired again. A token from an app that sends no id can't be tied to
  a phone. It keeps working and is listed so it can be removed by hand.
- 2026-12-24: The server decides when a chat's question is news (`server/alerts.py`, #158), so every device agrees. A
  question is sent once it has waited 10 seconds and its computer has confirmed it. It is told from the next one by
  when Claude last replied, and a restart repeats nothing. A chat "finished" when a turn of five minutes or more ends.
- 2026-12-24: Quiet hours are back, for all phone notifications. This replaces the note from October 19 that left them
  to iOS Focus. A question that still waits is sent when they end. Everything else from those hours is only in the app.
- 2026-12-24: Two permissions in one reply have the same last reply time. A prompt that can be answered from
  the apps has an id, and that decides. Otherwise the second is news when Claude Code's own line for it differs and
  either the chat stopped waiting in between or its transcript got a new entry (`last_ts`), which is where the answer to
  the first one goes. No change to the helper was needed. A card Claude writes about a question only updates the text of
  the open alert.
- 2026-12-24: Hiding text leaves the words out of the push itself, because the server can't know if a phone is locked.
  The link then has `-` in place of the computer's name. Until the iPhone app can find a chat by its ID alone, a tap
  only opens the app. The app doesn't show the setting yet either, so both can come together.
- 2026-12-24: An answered or dismissed alert is taken off phones with a silent push, only to apps that said they can
  (`can: ["clear"]`). The push gateway has a new kind for it, `clear`. A gateway from before refuses it, and the alert
  then stays on the phone until it's opened or swiped away.
- 2026-12-24: The project will run a relay and a notification service, so people can reach home without a VPN and get
  phone alerts without their own Apple key. Neither can read chats, and people can still use their own relay. Not running yet.
- 2026-12-24: What Switchboard keeps outside its programs is one list, `server/leftovers.py`, that every uninstall
  reads. `--purge` only removes names on it: people keep files of their own in `~/.config/switchboard`. "Nothing is
  left" is only printed when that list was gone through to the end. Saved keys get a question of their own. A check that
  could not be made never counts as "nothing there": what it was about is kept and named, with why. A backup of the home
  computer stays with `--purge` too and is named, because it's what someone needs when they regret the uninstall.
- 2026-12-24: Code changes and pull requests are read by the helper on the chat's own computer, inside `agent/sb.py`: every
  installer ships that one file, so a second one would be missing on computers set up earlier. A project's own git
  settings can start programs or name files on other computers, so git gets a small `.git` folder of ours and never sees
  the project's. A link or a pipe in the project's `.git` stops the reading. Large files kept with Git LFS can
  therefore show as changed when only their date did. Switchboard opens pull requests but never pushes, since a push
  writes to the project and runs its hooks. The chat does that.
  Both repositories are sent by GitHub's own id, because one owner can have a repository and its fork. When the
  repository, the branch or the commit isn't certain, there is no button and the app says why.
- 2026-12-24: The regular list of chats never opens anything in a chat's folder. A Mac without permission for Documents or
  Desktop would show its permission window for it. A chat's branch comes from what the chat itself wrote, and the
  folder is read only when a person opens the chat's changes.
- 2026-12-24: Which folders are the same project (`projects.py`, #220). A copy's own git remote `origin` decides. SSH and
  HTTPS forms, ports, sign-ins and capitals are taken off first. So a fork is a project of its own, and so is another repo
  with the same name. A folder without an origin is its own project on each computer, until the user joins it with another
  or a chat moves between two folders with the same name. A folder with another project's name is only suggested. Every
  join can be undone, and what was taken apart is never joined again by itself, also when both get the same origin, and
  also for a copy that leaves such a project: only the user joins it again. When it isn't sure, it keeps them apart,
  because a wrong join is worse than a missing one: only the user can put two origins in one project. The helper sends a
  hash of the origin and a short name to show, so the address and any token in it stay on that computer. A project's id comes from its key and stays when a folder gets its first origin. An origin that
  changes makes another project, because it may be a fork now. That goes for a joined folder and a split-off one too, and
  the project it left says which folder went, its new origin and when, until the user joins them again or says they are
  not the same.
- 2026-12-25: Switchboard never starts git by itself, and `tests/test_git_calls.py` fails when it does. A project's own
  settings can name programs that git runs, and a downloaded folder brings them along. The look for projects every 15
  minutes reads only a few plain files (`.git`, `HEAD`, `config`, and `gitdir` and `commondir` in a worktree). So it can't
  know a copy's commit, or what's uncommitted or unpushed, and no screen may say or suggest that copies match or are saved.
  Moving work (#224) has to ask git for that when the user moves it.
  The one exception: it does when someone opens a chat's changes or its pull request, through `_Git` only (#168).
- 2026-12-24: Looking for projects never opens a folder macOS asks about (Desktop, Documents, Downloads, Library, other
  drives and so on) by itself, unless the person put the Claude folder there. A project in one isn't listed.
- 2026-12-24: The server's, hub's and downloads' log files stop at 4 MB, with 3 old ones (#255, `server/logfile.py`). On a
  Mac launchd keeps each file open, so the server copies the text out and empties the file, which can lose a line written
  in that instant. On Windows cmd.exe would write on at the old place, so each part's output goes through a small Python
  program that writes the log. A change to the hub alone wouldn't have covered the other two. If that program ends on its
  own, the part writes the log itself from then on (`SWITCHBOARD_LOG` says where). Nothing stops because a line can't be
  written.
- 2026-12-24: One command makes a release (`native/scripts/release.py`), and without `--real` it is a practice. The
  practice never gets the signing and publishing settings, so it can't use them by mistake. A real release needs
  the owner's approval, given in a terminal for named versions, until a day, or for exactly what was built. It's a guard
  against mistakes, not against someone who controls the account.
- 2026-12-25: A release signs the programs that were built and approved, and doesn't build again for it. The download page
  goes out last, after the public source and the GitHub release, and `publish.sh --undo VERSION` takes it back (#216).
- 2026-12-25: A release never writes a password to a file. signtool takes one only on its command line, where other
  programs can see it, so the certificate is in the Windows account's store for as long as the signing takes (#216).
- 2026-12-25: Nothing a release publishes has the private repository's commit id: not `parts.json`, and not the server
  kit's `VERSION`, where servers can do without it (#216).
- 2026-12-24: A Codex run's record holds the session bus address (`DBUS_SESSION_BUS_ADDRESS`), and the run wrapper sets it
  before it reads the key (#300). tmux passes on only what its server started with, so its environment can't be used, and
  the address isn't secret. The key itself still goes only from the Secret Service into Codex.
- 2026-12-24: The server checks the release signature itself before it updates, which replaces the last part of the note
  from November 21. Python has no Ed25519, so `server/ed25519.py` does it in about 100 lines and is tested with the
  vectors of RFC 8032. The signed Rust hub could have done it, but a server can run without one. The public key is in the
  kit (`server/update.pub`, one key to a line, so a new key can be sent out before the old one goes). The first install
  still trusts HTTPS and the `.sha256` file, since a key that came with the same download would prove nothing.
- 2026-12-24: A chat name can be in any language, with emoji and punctuation. Line breaks, characters that show nothing
  and marks that turn the direction of text around are refused, because they can make one name look like another. The
  limit is 64 characters as people count them. The rule is in `server/chatnames.py`, `agent/sb.py` and sb-core's
  `names.rs`, and all three are tested with `tests/fixtures/chat_names.json`.
- 2026-12-24: One Codex run can hold several chats, since `/new` and `/resume` stay in the same terminal (#303). Its
  record follows the chat that is open now. The one before gets a record of its own that has ended, with its name and
  options. Only SessionStart and a prompt move a run to another chat, so a late hook from the old one can't.
- 2026-12-24: A run belongs to the Codex process it started (#303). A chat can start a second Codex, for example with
  `codex exec`, which runs hooks too and inherits the run's id. The run's own is the only Codex between the hook and the
  run's wrapper process (#464), and hooks from any other Codex change nothing. Volta's launcher
  is also named codex and stays running above the real one, so it isn't counted. When the run's own can't be told, the
  chat stays on the board, under the stand-in id if it has none yet. The helper sends the reason as `status_note` with the
  plain title. The server adds "(status not followed)" to the title only in its answer to the apps, and takes it off a
  new name, so nothing kept has it. The second Codex gets no row on the board. Codex tells the shells it
  starts which chat they're in (`CODEX_THREAD_ID`), and that's checked first. If nobody can tell whose hook it is, the
  run stays where it is.
- 2026-12-24: A Codex chat in the user's own terminal counts as gone only when that's certain: the computer restarted
  since its last hook, or its program's pid is gone or belongs to a newer program (#303) or one that isn't Codex (#464). Codex's shared background
  server can hold many chats under one pid, so a new chat ends the one before only when the program has a terminal.
- 2026-12-24: What a Codex chat's file and an account's names file said is kept in `state/codex/info.json` and
  `names.json`, by time and size, and read again only when those change (#305). Only chats that are shown are read.
- 2026-12-24: A Codex chat with no message yet has a row under a stand-in id made from its run id, marked `unsent`
  (#304), which replaces "no row" from December 16. It isn't ended by itself: a missing id can also mean its hooks
  didn't run, so it doesn't prove that the chat is unused. The server remembers nothing under a stand-in id.
- 2026-12-24: `codex app-server` gets its own process group, and the whole group is ended after each use and after a
  failed start (#304). npm's `codex` starts the real program, so ending only the first left the second running. A small
  shell process beside it ends the group when the helper itself is killed, which the link program does after a timeout.
- 2026-12-24: A Codex chat whose last run in Switchboard has ended counts as open in the user's own terminal only while its
  own Codex is seen running there (#410). When that can't be told, it stays stopped and can be resumed. It keeps the name
  and options of the run, which the tidy leaves alone while the chat is open.
- 2026-12-24: The helper's hourly tidy also removes what goes by age alone (#333, #268): attached files 7 days after the
  last one of that day, notes for a new chat 7 days after they were written or used, stop notes after 60 days, and held
  messages of closed terminals and prompt files of killed runs after a day. A note stays while a queued start or a running
  Claude Code names it, and all of them stay when the running programs can't be listed.
- 2026-12-24: `switchboard-node` limits its own log to 4 MB with one older part, by emptying the file it writes to. This
  replaces the October 16 note that left it for later. It only does that for the log paths Switchboard sets up.
- 2026-12-24: A server's version is the one its files had when it started. `VERSION` carries a SHA-256 of the server's Python files and `sb.py`, and a server whose files don't match it says it can't tell, with the reason in `version_note` of `GET /api/server`. `native/Cargo.toml` counts only in a git checkout, because a copied folder can hold files of two versions (#247). `mode` stays `checkout` for a copy that systemd runs, since it still can't update itself. Only its log comes from the journal.
- 2026-12-24: A script empties a folder on another computer only when the folder is new or has the `.switchboard-build`
  file the scripts put there. Old build folders get that file by hand, because nothing else proves a script made them.
- 2026-12-24: The export to the public repository copies a commit, never the files on disk, and a file the leak check
  can't read stops it.
- 2026-12-24: The Linux app is `~/.local/bin/switchboard-app`, because `switchboard` there is the server's command (#445).
  An app at the old name moves itself, only when that file is the very program that runs, and leaves a link. The
  server's installer moves one too, but only a compiled program that has the app's download name in it. Any other
  program there is moved to `switchboard-before`. An update that waited for the app to quit replaces only the app.
- 2026-12-24: Only a `prefs.json` from before the opt-in settings turns them on. With no `prefs.json` they start off,
  whatever other files there are, because the server is new or the file was lost. The check from October 16 took any file
  in the state folder, and the server's own first files came before it, so every new install since 0.8.5 started with the
  settings on (#276). Servers that already ran keep what they have: `prefs.json` can't tell a choice from the bug.
- 2026-12-24: `opt_in_answered` in `prefs.json` says the opt-in settings started off, so what's on was chosen. The one-time
  question for people who installed earlier (#276) skips servers that have it, and its answer is saved there too.
- 2026-12-24: People who already installed are asked once, in the apps, if they want to keep these settings on. The owner
  chose this over leaving them on or turning them off for everyone. The first answer from any device counts. Closing the
  question, saving other settings and running setup again don't. The server has the words, so every app says the same.
- 2026-12-24: Setup asks about every optional setting, and they all start off, phone notifications included (#316).
  The words are in `server/options.py` and nowhere else. Choices are saved together at the end, so quitting halfway
  changes nothing. A setting added later is off everywhere and is mentioned once (`options_seen`). The original automatic login behavior was later replaced by an opt-in choice. See [Install](install.md). There are no automatic updates to ask about.
- 2026-12-24: Setup's picture is drawn by its own crate with wgpu, away from the window, and handed to the app as images
  (#315). The text, switches and fields stay real controls, so the keyboard and screen readers work. It draws only while
  something moves, and still pictures take over when it can't.
  The words are in `server/options.py` and nowhere else. They name everything a setting sends, and
  `tests/test_options_sends.py` builds each request to check that. Choices are saved together at the end, so quitting
  halfway changes nothing. A setting added later is off everywhere and is mentioned once (`options_seen`). There are no automatic updates to ask about.
- 2026-12-25: Setup's first picture may take a second on Windows, so a still picture fills in after 0.3 seconds (#315). It
  is painted where the drawn one will have the same islands, and that one comes in over it. The search for the graphics chip starts before the window opens and is done once.
- 2026-12-24: A Codex chat counts as stopped once tmux says its session is gone and the Codex program under it has ended
  (#430). A Codex that outlives its terminal gets SIGTERM after 3 seconds and SIGKILL 2 seconds later. While tmux still
  has the session, nothing is signalled and the stop is reported as failed. The run remembers what a failed stop left, so
  the next try checks those programs too. One is signalled only when its number, start time and command still match, and the same goes for the wrapper it is looked for under. Without a readable list of processes nothing is ended, so it can be tried again.
- 2026-12-24: A hidden Codex chat comes back when it is started or gets a message again (#430). Its end doesn't count,
  because that is written down after the request to hide it.
- 2026-12-24: What's asked of a chat while it works adds up to one start of it: changed settings, messages and a move. The
  newest value wins only for the same setting. Before, the newest request replaced the one that waited, and a message and
  a relaunch each resumed the chat. Compacting doesn't add up with these, so it's refused until they're done.
- 2026-12-24: Whatever the helper reads from a project goes through `read_plain` (or `plain_text` and `plain_json`) in
  `sb.py`, and every folder list through `entry_is_dir` or `walk_plain` (#466). A downloaded project can hold a link to a
  file with no end, a pipe or a link to another computer. So only normal files are opened, up to a limit, and each link is
  read before it's followed. `tests/test_project_reads.py` tries all of them in each place: a new place gets a row there.
- 2026-12-24: Codex chats are read from Codex's own files (#174), in the folders of the Codex accounts. The user's own
  `~/.codex` is read only with **Show chats from your own Codex** (`setup_own_codex`) on. It starts off on every server,
  because the docs promised that folder is never used. Codex's tools get Claude's tool names, so the apps draw both the
  same way. `codex exec` runs and subagents stay out of History, like Claude's. Codex writes no price, so none is shown.
  Files Codex compressed (`.jsonl.zst`) are skipped: Python's own library can't read them before 3.14, and Codex has it
  off by default.
- 2026-12-24: Installing with `--no-hub` removes a hub that's already there (#446). A copy that just has no hub in it, run
  without that flag, leaves the installed one alone, as on Windows.
- 2026-12-24: Searching what was said (#169) uses one SQLite file with full-text search on each computer, from Python's own
  library. The server asks every computer at once and keeps no text. The index holds what was typed and answered, not tool
  output, which is most of a chat file and mostly noise. It's only
  made by a search, and only a search adds to it, so a computer nobody searches does no extra work.
- 2026-12-24: The search index takes at most 512 MB on the disk, with SQLite's side files counted (#169). It fills to 75%.
  Then the chats that were used longest ago go, down to 65%, and stay out until it's under 45%, so nothing is read over
  and over. It stops reading when the disk has under 1 GB free.
- 2026-12-24: A deleted chat isn't found from that moment on: every result is checked against the chat files (#169). A
  process of its own then takes the words out of the file. The server's regular look starts it, at most every 30 seconds,
  so nobody has to search first. SQLite's `secure_delete` isn't enough for that. The full-text table keeps deleted words
  until its parts are merged, and rows that SQLite moved between pages can leave a copy behind. So the full-text table is
  merged into one part and the messages are copied into a fresh table, a piece at a time. FTS5's own `secure-delete`
  needs SQLite 3.42 and doesn't cover the moved rows.
  A cleanup leaves a mark on the disk before the first word goes, and takes it away once it's done. If the mark is still
  there at the next start, the cleanup was stopped halfway, and the full-text table is made again from the messages:
  merging alone left up to 63 words behind in a few of several thousand kills. A damaged index is deleted at the regular look too.
  Two limits: a chat file rewritten in place keeps its old words in the index until the next search (they aren't shown),
  and a helper too old to know search never cleans the file.
  Measured on the home server with 16,310 made-up chats, 40 messages each: never above 408 MB; 0.05 to 0.26 s a search,
  without starting the helper; 32 s to read the first 6,000 chats; 4 s to take one deleted chat out of a 306 MB file.
- 2026-12-25: Google's models come through Antigravity CLI over the Agent Client Protocol (#95), not Gemini CLI. The client,
  `AcpClient` in `sb.py`, knows only the protocol, so other agents can use it (#170). It offers the agent no files and no
  terminals, never signs in for the user, and never answers yes by itself.
- 2026-12-25: An Antigravity chat has a keeper, a process of its own that runs the agent (#95). It's plainly detached, with no
  tmux: there is no terminal to show, and on Linux the link program's unit already leaves what it started running (#440). A
  quiet keeper ends itself and the next message starts one, so nobody sees a chat start or stop. A message that didn't go out
  is never sent later by itself. The setting, `acp_chats`, is off, and no server can turn it on yet.
- 2026-12-25: An Antigravity question is an answer card only when someone can see it, and it has a yes only when all of it can be read
  (#95). The keeper compares folder, tool and input again at the moment it answers. After a day without an answer it stops the turn.
- 2026-12-25: The model of an Antigravity chat is set over the protocol before a message goes out, and the message stays unsent when
  agy doesn't take it (#638), so no answer ever comes from another model than the one picked. Without an effort agy picks it.
  The list of models comes by itself for somebody who is signed in, but only where agy can read its sign-in without a prompt.
- 2026-12-26: OpenCode asks first because Switchboard gives it a settings file of its own through `OPENCODE_CONFIG` (#715). That
  policy is experimental, so every start checks what this OpenCode says its rules are, and doesn't start when they aren't there.
  The keeper is a second guard: a command, edit, web page or outside folder that has run without a question ends the turn.
  The person's own global rules still count, but not for a chat that another chat started.
- 2026-12-26: Before OpenCode starts in a folder that brings OpenCode settings of its own, the person says yes to it, also inside the
  Claude folder (#715). Plugins and MCP servers run at once and nothing can ask about them. The yes is kept with a fingerprint of
  those settings, so a change asks again. When Switchboard can't tell, it asks.
- 2026-12-26: An agent the helper, the server or the app doesn't know is refused, never started as Claude Code (#715).
- 2026-12-26: GitHub Copilot asks first over ACP, but it has ways past its questions (#716). Switchboard turns off its modes without
  questions before every message and only sends the message once Copilot says they're off, because a chat keeps such a mode when
  it's opened again. Its own commands aren't sent. A chat doesn't start where approvals are saved for the folder: Switchboard has
  no way to make Copilot ignore them, and the person removes them or uses Copilot in a terminal.
- 2026-12-26: A question of GitHub Copilot counts only for what it is about (#716). It can ask about a web page and then about the
  command that opens it, on the same tool call. A yes to the page alone doesn't make the command one that was asked about.
- 2026-12-25: The server's updater checks that it belongs to the server installed here before it does anything: its state
  folder must be the default one, or the one named in `server.env` or `env`, and the services must run from its own home
  folder. systemd and launchd go by the user and not by `HOME`, so a made-up home alone doesn't keep a test away from the
  real services (#476). `switchboard start` still restarts what runs, and only `--missing` leaves it alone.
- 2026-12-25: One install or update of the server at a time (#538): `install.lock` is held by an open file, so the system
  frees it however the installer ends, and no old lock can block the next one. The updater takes it first and hands it to
  the installer. Macs have no `flock` command, so there Perl takes it. An installer that finds `app.old` puts that server
  back before anything else. It can't tell whether the newer one ever worked, so if that one did and the next install
  fails, the older one runs again. The updater leaves `app.old` for it when the running server isn't the version in `app`.
- 2026-12-25: `app.old` is deleted in one place only, once the new server has answered (or none was to be started). However
  an install ends before that (Ctrl-C, TERM, a closed window, lost ssh, a print that fails), the old server goes back, and the
  text goes by what is then in place. Without systemd or launchd, each part runs in a session of its own, so stopping an
  install from the terminal doesn't stop the parts it has started. What has to be done to the end ignores the signals and
  isn't started over by a trap: in a Mac's bash (3.2), Ctrl-C that ends a command in a loop ends the script. A disk that can't
  lock files gets a notice and no lock (#538).
- 2026-12-25: A file that is there and won't open is never written over, also not with what its older `.bak` held and also
  not when the user asked for the save (`durable.put`, #555). The change is refused and says so. A store the server keeps in
  memory (`durable.Memory`) isn't loaded until its file opens: it is tried again before every use, and then the file is
  the store and nothing from memory is mixed in. We first took in the rows the memory lacked at the next save, and older
  rows then won over newer ones and removed ones came back. Until it opens, changes are refused, and what the server
  notes by itself waits or is dropped. A change that can't be saved later on is taken back and said. No restart needed.
  For the files in the 2026-11-21 entry the `.bak` now gets the new contents first and the file after that, so at every
  moment one of the two is whole, and at the end what was taken out is in neither.
- 2026-12-25: On a disk that takes capitals and small letters for the same (a Mac's, and some Linux uses), the Linux app's
  `~/.config/Switchboard` and `~/.local/share/Switchboard` are the server's own folders. The uninstall asks the disk and then
  removes only the files it knows. Whatever asks for it, a folder that holds `home-backup`, or has the server's settings or
  history in it, is never removed whole, and one that can't be told apart is kept and named.
- 2026-12-25: A server takes a tool off a computer only when someone disconnected or deleted it on this server, and it
  writes that down (`drops` in `library.json`) until it's done. It used to take off whatever its library didn't list, so a
  server with a new data folder emptied every computer its hub still had (#591). With no `prefs.json` it also tells the
  computers only the optional settings someone chose there (`options_unsent` names the others), and finishing setup chooses
  all it showed. Computers keep the rest as they had it, and Settings says so. A helper from before this would turn off what
  isn't named, so it hears nothing until all of them are chosen.
  A disconnect that waited for a computer that was off before this update is forgotten, because an old library can't tell
  it from a tool it never knew.
- 2026-12-25: The same goes for **Anywhere in home** (#597). `fleet.json` keeps `roam` for a computer only once somebody
  chose it on this server, on or off, and only then does the poll carry it. Until then the computer keeps its own, reports
  it, and Settings shows that. In a list from before this a missing `roam` meant on. It now means nobody chose, too: the
  computers were told on already and keep that. One where it was turned on while the computer was off stays limited until
  someone does it again. A `fleet.json` that comes back from its copy, or won't open, limits only the computers with a
  choice in it, because the others would never be told otherwise. If a computer's own settings file is damaged while nobody
  chose here, it stays limited until someone does.
- 2026-12-25: Model notes are published on their own branch of the public repository (`model-notes`), not on `main` (#637).
  `export.py` makes `main` equal to this repository at each release, so a note published there would be lost. A file with
  anything wrong in it is refused whole. The published and the shipped file are merged note by note, the one checked last
  counts, and a note that was taken back stays away until one that was checked later replaces it. The branch is in
  the repository the releases are in, because the owner wants no second one. GitHub's rules keep the key that publishes out
  of every other branch and tag, and a push starts no workflow there. The AI steps get no file tool at all, not even for one
  file: they give a structured answer, and a script without AI writes it. A point counts only if that script saw the checking agent open its sources.
- 2026-12-25: The setting for idle chats is now the longest wait, and free memory decides how much of it a chat gets
  (#645, `server/sleep.py`). Below a tenth free, a chat sleeps once its cache is cold. Below a quarter, it gets a quarter
  of the wait. One that came back within a day of sleeping gets all of it. No model is asked. Whatever can't be
  checked keeps a chat up, and a computer that doesn't report its free memory gets the wait as set.
- 2026-12-25: A chat that stands at a permission, at a question asked with a tool or at a sub-chat's question never sleeps
  (#645), because a stop would cut that call off. A question in the text of a finished reply still sleeps with the chat, as
  since 0.9.6. A transcript that doesn't say which it is counts as the first.
- 2026-12-25: These rules only count on a computer whose helper says `sleep_check` (#645). With an older one the waits from before
  stay, and a chat that asked something stays up, because that helper wouldn't notice a permission.
- 2026-12-25: A stopped terminal loses what is typed in it, so a draft holds until its device wasn't heard of for a week
  (#645). A shorter wait than the setting needs an app that reports drafts, and no older app with the chat open.
- 2026-12-25: Codex chats sleep too, which replaces the 2026-12-16 rule. Their own computer decides. It looks at the
  transcript, the processes, the tmux clients and the text box on the screen, because Codex doesn't say when something is
  typed there. Any program under Codex counts as work, except a tool server with exactly the command and arguments in its settings. A screen it can't read keeps the chat up. A sleeping Codex chat takes a message as the first prompt of its
  resume. A running one still can't be sent any.
- 2026-12-25: Nobody is told about chats that aren't in use (#645). The card's data stays for older apps, with `show: false`.
- 2026-12-25: A server that starts without `prefs.json` puts nothing to sleep until setup is finished or the wait is
  chosen (#598), because the stars and **Keep running** marks may be lost with it. A server without a hub does put chats to
  sleep, since it has no terminals to ask about (#571).
- 2026-12-26: A Codex signed in at its normal place is that computer's Default Codex account, `codex-default` (#915), like
  Claude's. The helper only asks `codex login status`. Nothing of Switchboard's is written to `~/.codex`: the hooks, their
  trust and the folder's trust go on the command line of each run with `-c`. Removing the account hides it, and signing it
  out or putting a key on it is refused. A start that names no account takes it only when no other was added. Its folder
  also has the person's own chats, so only those Switchboard ran are listed unless `setup_own_codex` is on.
- 2026-12-26: An older helper, or an answer that didn't come, is "can't tell", never "not there" (#915).
- 2026-12-26: The limits for chats that chats start are the person's to set (#914), 0 for none. The three limits now hold for a
  sub-chat too, where only the one for a chat did before. An item that a chat sent no longer takes one of the 100 places for
  what the person plans, because the line has limits of its own.
- 2026-12-26: The owner wants no approvals at all for Antigravity sub-chats, as a choice for each computer (#925). The server
  asks nothing then, and the computer checks its own copy of the switch, which every check-in says again. It is a setting of
  Switchboard and changes nothing in Antigravity's own files. It can be turned on only by a request from an app, which is told by
  its User-Agent, as for every other setting.
- 2026-12-29 (#180) The default voice call uses the selected chat for the work and the phone for speech. A local cue can
  answer right away while the chat works. The reader speaks sentences as they arrive. This records the design in use.
  We still need timings from real short and long chats before deciding whether to add a separate fast model by default.

- 2026-12-29. Keep published history intact. Correct obsolete documentation links in the current files.
  Preserve required license and attribution notices. Review any proposed change to older revisions separately
  before agreeing to it. Keep the revision inventory out of public documents.
- 2026-12-31. Which Codex hooks Switchboard trusts on the person's own `~/.codex`: only the ones it gives on the command
  line of that run. Three things must fit. The command is exactly the one just given. The name Codex lists is the made-up
  path for command-line options (`/<session-flags>/config.toml`, on Windows `C:\<session-flags>\config.toml`), an event and
  `0:0`, from start to end. The source Codex lists is `sessionFlags`. A file, a project folder or a config somebody else
  controls can't widen this: Codex names a hook from a file by that file's own path, with the source `user` or `project`,
  Windows allows no `<` in a file name, and on a Mac or Linux only root can make a folder in `/`. The hash is the one Codex
  gives for that hook, and it's passed for this run only. Nothing is written to `~/.codex`.
