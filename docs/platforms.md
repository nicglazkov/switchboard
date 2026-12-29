# Platform support

This table describes the source tree. It does not promise a download or a release date.
See [The apps](apps.md) for availability. Phone clients control chats running on computers.

**Done** means the main action is implemented. **Partial** means controls or coverage differ.
**Planned** means the client lacks the feature today and has no promised delivery date.
**N/A** means the named system facility does not apply. **Code** records source review only.
Use **Tried** only with a platform, build and result in the notes.
Include all five platforms in the pull request's Platform support section for code changes, even without a feature label. Say which apps stay the same.

The five agent rows describe where Switchboard can start each agent. The desktop columns cover the local host. Both phones control a remote host and never run an agent locally. Official vendor support, subscription terms and current OS minimums are **not checked** for any agent. The source checks are in `agent/sb.py` (advertised features and Windows exclusions), `server/server.py` (start routing), `native/crates/sb-desktop/src`, `ios/App` and `android-native/app/src/main`.

Run `python3 scripts/check-platforms.py` locally before review. Use `--base COMMIT` to include committed changes since a local base. For a change that leaves this table accurate, add `--reason "Explain what stayed the same"` and include that reason in the review.

| Feature | Mac | Windows | Linux | iPhone | Android | Check | Scope |
|---|---|---|---|---|---|---|---|
| Claude Code | Done | Done | Done | Done | Done | Code | Run Claude Code on the computer that holds the project. |
| Start Codex | Done | Done | Done | Done | Partial | Code | Windows needs a native Codex installation. On Android choose a computer that supports Codex. |
| Antigravity | Done | Done | Done | Done | Done | Code | Windows computers need the node. |
| OpenCode | Done | Planned | Done | Done | Done | Code | Run on Mac or Linux. Both phones control remote chats. |
| GitHub Copilot | Done | Planned | Done | Done | Done | Code | Run on Mac or Linux. Both phones control remote chats. |
| Star a chat | Done | Done | Done | Done | Done | Code | Android offers Star chat and Remove star in chat details and the chat menu. |
| Text chats without a terminal | Done | Done | Done | Done | Done | Code | Antigravity, OpenCode and GitHub Copilot use a message queue. Availability depends on the remote helper. |
| Chat and Terminal switch | Done | Done | Done | N/A | N/A | Code | Desktop Claude Code and Codex tabs require both controls. Phone apps use separate views. |
| Independent folder checks | Partial | Partial | Partial | Partial | Planned | Code | Desktop and iPhone run enabled Git checks from Review and pictures. Tests and untracked files are outside the check. |
| Review imported pictures | Done | Done | Done | Done | Planned | Code | Import PNG files for a job report. Desktop compares side by side. |
| Quick chat | Done | Done | Done | Done | Partial | Code | Press Command or Control with Shift and J on desktop. On iPhone use Command with Shift and J. With Auto, desktop and iPhone let you select files before choosing the destination computer. Android supports a quick message, uploads and More options. Auto file selection differs by client. |
| Board by state | Done | Done | Done | Partial | Done | Code | Phones group chats in a list. Android also filters by state or star and groups by computer. |
| Provider icons | Done | Done | Done | Done | Done | Code | Built-in letters and shapes are available without a downloaded icon set. |
| Branch, changes and pull requests | Done | Done | Done | Done | Done | Code | Open a chat in a Git repository. Pull request details depend on the computer’s GitHub access. |
| Chat states | Done | Done | Done | Done | Partial | Code | Android shows fewer agent details. |
| Chats sent by agents | Done | Done | Done | Done | Done | Code | Expand a group to see its chats. |
| Move to my chats | Done | Done | Done | Done | Planned | Code | Sent tasks only. The server must support takeover. |
| Separate windows and pinned tabs | Done | Done | Done | Partial | Partial | Code | On iPhone, open the tab list from a chat, reorder tabs or close a group. Manage chat edits shared groups and stars. Separate windows are desktop only. Android can reopen or close a tab during the current session. |
| New chat | Done | Done | Done | Done | Partial | Code | Android has fewer start options. |
| Automatic computer choice | Done | Done | Done | Done | Done | Code | The server picks an available computer. |
| Folder trust | Done | Done | Done | Done | Partial | Code | Android has fewer setup controls. |
| Start fresh or resume | Done | Done | Done | Done | Partial | Code | Choices depend on the chat. |
| Handoff to another computer | Done | Done | Done | Done | Partial | Code | Available context depends on the receiving agent. |
| Fork a chat | Done | Done | Done | Done | Partial | Code | Requires an agent that can copy the conversation. Android shows Fork when the computer advertises support for that agent. |
| Stop and dismiss | Done | Done | Done | Done | Done | Code | Actions depend on the chat state. |
| Rename a chat | Done | Done | Done | Done | Done | Code | Names are saved on the server. Android offers Rename in chat details on supported computers. |
| Link related chats | Done | Done | Done | Done | Planned | Code | Threads keep earlier chats together. |
| [Second opinion](features/review-and-pictures.md) | Partial | Partial | Partial | Partial | Planned | Code | Ask Claude Code about a Codex change summary. Follow up on the same revision and open linked lines when available. |
| [Show me](features/review-and-pictures.md) | Partial | Partial | Partial | Partial | Planned | Code | Compare still PNG files exported by the project. On iPhone choose Show both pictures. |
| Send messages | Done | Done | Done | Done | Done | Code | Desktop and iPhone offer Send when awake and idle with a supported helper. Waiting never wakes the chat. |
| Composer shortcuts | Partial | Partial | Partial | Done | Partial | Code | Claude Code and Codex slash commands, file mentions, and mode controls on iPhone. |
| Attach files | Done | Done | Done | Done | Done | Code | File pickers vary by system. |
| Question cards | Done | Done | Done | Done | Partial | Code | Some questions still need the terminal. |
| Permissions and plans | Done | Done | Done | Done | Partial | Code | Requires a matching prompt. |
| Chat terminal | Done | Done | Done | Done | Done | Code | Requires the hub and a terminal-backed chat. |
| Local shell tabs | Done | Partial | Done | N/A | N/A | Code | A phone cannot run the desktop shell host. |
| Terminal appearance | Done | Done | Done | Done | Done | Code | Size and color controls vary by client. |
| Transcript | Done | Done | Done | Done | Done | Code | History depends on the agent’s saved messages. iPhone can clear saved terminal screens for closed tabs. |
| Browse files | Done | Done | Partial | Done | Partial | Code | Linux pickers need a desktop portal. |
| History and threads | Done | Done | Done | Done | Partial | Code | On Android open History in Settings or look under Earlier. A parent chat must be in the loaded list to open it from a thread. |
| Search chats | Done | Done | Done | Done | Done | Code | Desktop and iPhone open individual matches in context. Coverage depends on the computer’s index. |
| Compact a thread | Done | Done | Done | Done | Planned | Code | Requires a supported agent. |
| Account management | Done | Done | Done | Partial | Partial | Code | Phone sign-in options are limited. |
| Choose an account | Done | Done | Done | Done | Partial | Code | Choose from accounts on the selected computer. Android lets you choose a Codex or Claude Code account for a new chat on a specific computer. |
| Usage | Done | Done | Done | Done | Partial | Code | On either phone, open Usage to add an account or sign in. Verified Google accounts share one row across computers. Android shows usage and reset times when reported. Tap a signed-out row for Accounts. OpenCode and GitHub Copilot do not report limits. |
| Daily budget | Done | Done | Done | Done | Partial | Code | The server enforces the configured limit. On Android, enabling a hard limit with both fields blank offers a daily cap of 20% of the weekly allowance. Prepaid credit has no plan budget. Android lacks iPhone’s saved pending changes. |
| Cold chat warning | Done | Done | Done | Done | Done | Code | Review held messages before sending. |
| Library | Done | Done | Done | Done | Partial | Code | Manage reusable tools and versions. Android lets you choose tools for a new Claude chat or save a change in chat details for the next launch. |
| Library secrets | Done | Partial | Partial | Done | Partial | Code | Windows and Linux may show a command to run. |
| Attach a tool | Done | Done | Done | Done | Planned | Code | Availability depends on the chat. |
| Server notes | Done | Done | Done | Partial | Planned | Code | Phone screens show fewer details. |
| Shared agent context | Done | Done | Done | Done | Planned | Code | On iPhone open Settings, then Chats and home computer. |
| Shared files | Done | Done | Done | Done | Planned | Code | Preview shared instructions, skill files and selected preferences for one computer. Apply reviewed changes with backups. |
| Context window settings | Done | Done | Done | Done | Planned | Code | On iPhone open Settings, then Chats and home computer. |
| Idle cleanup | Partial | Partial | Partial | Partial | Partial | Code | On iPhone set idle and leftover command waits in Chats and home computer. |
| Notifications | Partial | Partial | Partial | Done | Partial | Code | Desktop can minimize on close and keep alerts on until Quit. iPhone needs push setup. Android checks for alerts on board updates and periodically in the background. Dismiss a chat alert on iPhone or in desktop Notices to clear it everywhere. |
| Alert choices | Partial | Partial | Partial | Done | Planned | Code | iPhone offers separate switches. |
| Widgets | Planned | Planned | Planned | Done | Partial | Code | Android shows online computers, chats that need you, plan usage and a weekly trace. Each widget shows when it last updated. |
| Desktop status item | Done | Done | Done | N/A | N/A | Code | Click the tray count to step through chats that need you. Linux needs AppIndicator support. |
| Live Activities | N/A | N/A | N/A | Done | Planned | Code | This uses an iPhone system feature. |
| Pairing | Partial | Partial | Partial | Done | Done | Code | Phones can scan a code. |
| Find or host a server | Done | Done | Done | Partial | Partial | Code | Phones connect to a home computer. If the port changes, type the new address and confirm which saved address to replace. |
| Remove paired devices | Done | Done | Done | Done | Partial | Code | Managed through the home computer. |
| Add a computer | Done | Done | Done | Done | Done | Code | Requires a reachable helper. |
| Computer settings | Done | Done | Done | Done | Partial | Code | Folder, roaming, kind, rename, keep awake, agent questions, editable capabilities, reorder and remove. |
| Connect away from home | Done | Done | Done | Done | Done | Code | Pair devices first. |
| Change home computer | Partial | Partial | Partial | Planned | Planned | Code | Moving and restoring a home require the command line. |
| [Choose which computer stays home](features/move-or-replace-home.md) | Done | Done | Done | Done | Done | Code | If two computers claim the same home, connect to the one to keep and confirm the choice in Settings. |
| Server settings and updates | Done | Done | Done | Done | Partial | Code | Android shows waiting helper and server updates on Chats and can put them off. On iPhone, check disk space, copy server details, read logs, restart the server or update the server and model notes. |
| Appearance and text size | Done | Done | Done | Done | Partial | Code | Android has fewer themes. |
| Chrome integration | Done | Done | Done | Done | Partial | Code | iPhone shows Chrome status across computers, sets the default Chrome computer and picks per chat. Android New chat can choose a Chrome computer. |
| Computer use settings | Done | Done | Done | Partial | Planned | Code | On iPhone, choose a supported computer for Claude Code in New chat or open Options in a compatible chat. |
| Undo desktop setup | Done | Done | Done | N/A | N/A | Code | Undo individual changes or the listed group. Only selected pairings lose access. A separate step stops a newly installed home server and backs up its files if setup can verify them. |
| Review app removal | Done | Done | Done | N/A | N/A | Code | On supported Mac and Linux installs, remove matching helpers if needed before moving the app to the Trash. Use the package manager for packaged Linux installs and the uninstaller on Windows. |
| App updates | Done | Partial | Done | Planned | Planned | Code | Windows uses an installer. Phone distribution is separate. iPhone includes offline release notes in About Switchboard. |
| Page timings | N/A | N/A | N/A | Done | N/A | Code | Settings shows the latest time to display content, including saved results. Readings clear when you quit. |
| Codex details | Done | Done | Done | Done | Partial | Code | Desktop and iPhone can change approvals on restart for managed chats. Answer pending Codex questions in Terminal. |
| Silk Compute accounts | Done | Done | Done | Done | Partial | Code | Account setup requires a supported client. |
| Voice and dictation | Done | Done | Done | Done | Partial | Code | Desktop and iPhone have Talk on the board and in chats. Local speech supports slower replay. Desktop offers F6, F7 or F8. On Windows and Linux, speaking over a reply depends on the headset, echo cancellation and recognizer. You may need to repeat your words. Optional Board helper uses Claude Haiku on desktop and iPhone. Android Voice is new and has never been tried on a phone. It uses on-device English recognition on Android 12 or later and an installed offline voice. Calls end when you leave the app. Check countdown cancellation, speech over replies and long pauses on two phones. |
| App links | Partial | Partial | Partial | Done | Partial | Code | Desktop opens session and Needs you links. Test both cold launch and an open app after installation. Phone link handling varies by destination. |
| Accessibility | Partial | Partial | Partial | Partial | Partial | Code | Full screen reader coverage still needs device checks. |
| Keyboard shortcuts | Done | Partial | Partial | Partial | Partial | Code | On iPhone use Command with Shift and a bracket to step through Chats and open tabs. Terminal modifiers differ. |
| Command palette and menus | Done | Done | Done | Partial | Partial | Code | The iPhone Actions list opens from Search or a chat. It includes Jobs, Waiting tasks, Activity, Schedules, Connections and Provider setup when available. Android offers contextual menus. |
| Claude Code subagents | Done | Done | Done | Done | Planned | Code | Open a supported chat to see subagent text. Child chats have their own list. |
| Sub-chat trees | Done | Done | Done | Done | Partial | Code | Android has fewer management controls. |
| Schedule a chat | Done | Done | Done | Done | Partial | Code | Desktop, iPhone and Android list waiting work and support retry and folder approval. Desktop shows the earliest start when known. |
| Prepare a project | Done | Done | Done | Done | Planned | Code | Review commands, missing tools, key names and account checks before running setup. |
| Carry on after sleep | Done | Done | Done | Done | Planned | Code | Save after replies, mark work safe to repeat and choose which copy can push through Switchboard. [Direct Git pushes have limits](features/working-together.md#carry-on-when-a-computer-sleeps). |
| Projects | Done | Done | Done | Done | Partial | Code | Android supports grouping, splitting and undoing joins in Computers. Desktop and iPhone default to projects. Join projects, undo a join, split folders, set the Auto copy and compare notes. Grouping doesn’t save files. Desktop and iPhone show conflicting versions side by side. Choose one to save for the project without changing the original files. |
| Master jobs | Done | Done | Done | Done | Partial | Code | Desktop and iPhone can start jobs, wait for plan approval, show both copies after a conflict and open one draft for a group of issues. Android can open existing jobs, inspect workers, pause, resume and stop. |
| Connections | Done | Done | Done | Done | Planned | Code | Inspect the route to a paired computer. |
| Change model and effort | Done | Done | Done | Done | Partial | Code | Desktop and iPhone show interrupted switches. Open Switch model to finish or dismiss one. Android offers next-message and ongoing switches on supported chats. |
