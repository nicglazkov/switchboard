# Platform support

This table describes the source tree. It does not promise a download or a release date.
See [The apps](apps.md) for availability. Phone clients control chats running on computers.

**Done** means the main action is implemented. **Partial** means controls or coverage differ.
**Planned** means the client lacks the feature today and has no promised delivery date.
**N/A** means the named system facility does not apply. **Code** records source review only.
Use **Tried** only with a platform, build and result in the notes.
Include all five platforms in the pull request's Platform support section for code changes, even without a feature label. Say which apps stay the same.

The five agent rows describe where Switchboard can start each agent. The desktop columns cover the local host. Both phones control a remote host and never run an agent locally. Official vendor support, subscription terms and current OS minimums are **not checked** for any agent. The source checks are in `agent/sb.py` (advertised features and Windows exclusions), `server/server.py` (start routing), and `native/crates/sb-desktop/src`. Phone sources are outside the public repository.

Run `python3 scripts/check-platforms.py` locally before review. Use `--base COMMIT` to include committed changes since a local base. For a change that leaves this table accurate, add `--reason "Explain what stayed the same"` and include that reason in the review.

| Feature | Mac | Windows | Linux | iPhone | Android | Check | Scope |
|---|---|---|---|---|---|---|---|
| Claude Code | Done | Done | Done | Done | Done | Code | Run Claude Code on the computer that holds the project. |
| Start Codex | Done | Done | Done | Done | Done | Code | Windows needs a native Codex installation. On Android choose a computer that supports Codex. |
| Antigravity | Done | Done | Done | Done | Done | Code | Windows computers need the node. |
| OpenCode | Done | Planned | Done | Done | Done | Code | Run on Mac or Linux. Both phones control remote chats. |
| GitHub Copilot | Done | Planned | Done | Done | Done | Code | Run on Mac or Linux. Both phones control remote chats. |
| Star a chat | Done | Done | Done | Done | Done | Code | Android offers Star chat and Remove star in chat details and the chat menu. |
| Text chats without a terminal | Done | Done | Done | Done | Done | Code | Antigravity, OpenCode and GitHub Copilot use a message queue. Availability depends on the remote helper. |
| Chat and Terminal switch | Done | Done | Done | Done | Done | Code | Open a Claude Code or Codex chat with terminal support. Use Show the terminal on either phone. ACP chats have no terminal. |
| Independent folder checks | Partial | Partial | Partial | Partial | Planned | Code | Desktop and iPhone run enabled Git checks from Review and pictures. Tests and untracked files are outside the check. |
| Review imported pictures | Done | Done | Done | Done | Done | Code | Import PNG files for a job report. On Android compare two pictures or replace a set for the reviewed commit. |
| Quick chat | Done | Done | Done | Done | Partial | Code | Press Command or Control with Shift and J on desktop or Android, or Command with Shift and J on iPhone. Android opens a sheet. Choose a computer to attach files. On a hardware keyboard Shift with Enter adds a line. |
| Board by state | Done | Done | Done | Partial | Done | Code | Phones group chats in a list. Android also filters by state or star and groups by computer. |
| Provider icons | Done | Done | Done | Done | Done | Code | Built-in letters and shapes are available without a downloaded icon set. |
| Branch, changes and pull requests | Done | Done | Done | Done | Done | Code | Open a chat in a Git repository. Pull request details depend on the computer’s GitHub access. |
| Chat states | Done | Done | Done | Done | Partial | Code | Android shows fewer agent details. |
| Chats sent by agents | Done | Done | Done | Done | Done | Code | Expand a group to see its chats. |
| Move to my chats | Done | Done | Done | Done | Done | Code | Sent tasks only. The server must support takeover. |
| Separate windows and pinned tabs | Done | Done | Done | Partial | Partial | Code | On iPhone, open the tab list from a chat, reorder tabs or close a group. Manage chat edits shared groups and stars. Separate windows are desktop only. Android can reopen or close a tab during the current session. |
| New chat | Done | Done | Done | Done | Partial | Code | Android supports a chat name, account and start time. Custom output styles differ. |
| Automatic computer choice | Done | Done | Done | Done | Done | Code | The server picks an available computer. |
| Folder trust | Done | Done | Done | Done | Partial | Code | Review the folder before starting or retrying a chat. Setup choices depend on the computer. |
| Start fresh or resume | Done | Done | Done | Done | Done | Code | Choices depend on the chat. |
| Handoff to another computer | Done | Done | Done | Done | Partial | Code | Choose a summary or the whole chat when supported. On Android project files stay on the original computer. |
| Fork a chat | Done | Done | Done | Done | Done | Code | Requires an agent that can copy the conversation. Android shows Fork when the computer advertises support for that agent. |
| Stop and dismiss | Done | Done | Done | Done | Done | Code | Actions depend on the chat state. |
| Rename a chat | Done | Done | Done | Done | Done | Code | Names are saved on the server. Android offers Rename in chat details on supported computers. |
| Link related chats | Done | Done | Done | Done | Done | Code | In Android History choose a chat, then the one that came before it. |
| [Second opinion](features/review-and-pictures.md) | Partial | Partial | Partial | Partial | Planned | Code | Ask Claude Code about a Codex change summary. Follow up on the same revision and open linked lines when available. |
| [Show me](features/review-and-pictures.md) | Partial | Partial | Partial | Partial | Planned | Code | Compare still PNG files exported by the project. On iPhone choose Show both pictures. |
| Send messages | Done | Done | Done | Done | Done | Code | Desktop and iPhone offer Send when awake and idle with a supported helper. Waiting never wakes the chat. |
| Composer shortcuts | Partial | Partial | Partial | Done | Done | Code | Claude Code and Codex slash commands, file mentions and Claude mode controls on both phones. |
| Attach files | Done | Done | Done | Done | Done | Code | File pickers vary by system. |
| Question cards | Done | Done | Done | Done | Partial | Code | Some questions still need the terminal. |
| Permissions and plans | Done | Done | Done | Done | Done | Code | Answer a matching prompt or review a complete plan. Android also offers separate approval defaults for Claude Code and Codex. |
| Chat terminal | Done | Done | Done | Done | Done | Code | Requires the hub and a terminal-backed chat. |
| Local shell tabs | Done | Partial | Done | N/A | N/A | Code | A phone cannot run the desktop shell host. |
| Terminal appearance | Done | Done | Done | Done | Done | Code | Size and color controls vary by client. |
| Transcript | Done | Done | Done | Done | Done | Code | History depends on the agent’s saved messages. iPhone can clear saved terminal screens for closed tabs. |
| Browse files | Done | Done | Partial | Done | Done | Code | Android lists places, recent folders and file previews on the chosen computer. Linux pickers need a desktop portal. |
| History and threads | Done | Done | Done | Done | Done | Code | On Android open History in Settings or Earlier in chat details. You can open a parent outside the current list. |
| Search chats | Done | Done | Done | Done | Done | Code | Desktop and iPhone open individual matches in context. Coverage depends on the computer’s index. |
| Compact a thread | Done | Done | Done | Done | Done | Code | On Android check the estimate in History and follow the request on its progress page. |
| Account management | Done | Done | Done | Partial | Partial | Code | Phone sign-in options are limited. |
| Choose an account | Done | Done | Done | Done | Partial | Code | Choose from accounts on the selected computer. Android lets you choose a Codex or Claude Code account for a new chat on a specific computer. |
| Usage | Done | Done | Done | Done | Partial | Code | On either phone, open Usage to add an account or sign in. Verified Google accounts share one row across computers. Android shows provider marks, usage and reset times when reported. Tap a signed-out row for Accounts. OpenCode and GitHub Copilot do not report limits. |
| Daily budget | Done | Done | Done | Done | Done | Code | The server enforces the configured limit. On Android, enabling a hard limit with both fields blank offers a daily cap of 20% of the weekly allowance. Prepaid credit has no plan budget. Android keeps unsaved percentages on this phone for the selected home and account. Tap Save to apply each edit. |
| Cold chat warning | Done | Done | Done | Done | Done | Code | Review held messages before sending. |
| Library | Done | Done | Done | Done | Done | Code | Manage reusable tools and versions. Android lets you choose tools for a new Claude chat or save a change in chat details for the next launch. |
| Library secrets | Done | Partial | Partial | Done | Done | Code | Windows and Linux may show a command to run. Android can copy or share that command. |
| Attach a tool | Done | Done | Done | Done | Done | Code | On Android choose tools in a Claude chat. Changes to an existing chat take effect on its next launch. |
| Server notes | Done | Done | Done | Partial | Planned | Code | Phone screens show fewer details. |
| Shared agent context | Done | Done | Done | Done | Done | Code | On both phones open Settings, then Chats and home computer. |
| Shared files | Done | Done | Done | Done | Partial | Code | Preview shared instructions, skill files and selected preferences. Android applies reviewed changes one file at a time and offers undo. |
| Context window settings | Done | Done | Done | Done | Done | Code | On both phones open Settings, then Chats and home computer. |
| Idle cleanup | Partial | Partial | Partial | Partial | Partial | Code | On iPhone set idle and leftover command waits in Chats and home computer. |
| Notifications | Partial | Partial | Partial | Done | Partial | Code | Desktop can minimize on close and keep alerts on until Quit. iPhone needs push setup. Android checks on board updates and periodically in the background. Closed-app push needs Firebase setup and a messaging service. Dismiss a chat alert on iPhone or in desktop Notices to clear it everywhere. |
| Alert choices | Partial | Partial | Partial | Done | Done | Code | On Android turn on notifications, then choose questions, finished replies and work in progress separately. |
| Widgets | Planned | Planned | Planned | Done | Partial | Code | Android offers launcher widgets for computers, chats that need you, plan usage, a weekly trace and a week strip. Lock screen layouts differ. |
| Desktop status item | Done | Done | Done | N/A | N/A | Code | Click the tray count to step through chats that need you. Linux needs AppIndicator support. |
| Live Activities | N/A | N/A | N/A | Done | N/A | Code | This uses an iPhone system feature. |
| Pairing | Partial | Partial | Partial | Done | Done | Code | Phones can scan a code. |
| Find or host a server | Done | Done | Done | Partial | Partial | Code | Phones connect to a home computer. If the port changes, type the new address and confirm which saved address to replace. |
| Remove paired devices | Done | Done | Done | Done | Done | Code | On Android open Devices to remove another device. Use a different device to remove this phone. |
| Add a computer | Done | Done | Done | Done | Done | Code | Requires a reachable helper. |
| Computer settings | Done | Done | Done | Done | Partial | Code | Android includes per-computer sub-chat limits. Some diagnostics and shortcuts differ. |
| Connect away from home | Done | Done | Done | Done | Done | Code | Pair devices first. |
| Change home computer | Partial | Partial | Partial | Planned | Planned | Code | Moving and restoring a home require the command line. |
| [Choose which computer stays home](features/move-or-replace-home.md) | Done | Done | Done | Done | Done | Code | If two computers claim the same home, connect to the one to keep and confirm the choice in Settings. |
| Server settings and updates | Done | Done | Done | Done | Partial | Code | Both phones show disk space, server details, logs, restart and update controls in Chats and home computer. Setup review and release links differ. |
| Appearance and text size | Done | Done | Done | Done | Done | Code | Both phones offer 23 color sets and follow system text size. Android saves its color choice on this phone. |
| Chrome integration | Done | Done | Done | Done | Partial | Code | On both phones compare Chrome status in Settings and choose a default computer. Android New chat changes the default as well. |
| Computer use settings | Done | Done | Done | Partial | Planned | Code | On iPhone, choose a supported computer for Claude Code in New chat or open Options in a compatible chat. |
| Undo desktop setup | Done | Done | Done | N/A | N/A | Code | Undo individual changes or the listed group. Only selected pairings lose access. A separate step stops a newly installed home server and backs up its files if setup can verify them. |
| Review app removal | Done | Done | Done | N/A | N/A | Code | On supported Mac and Linux installs, remove matching helpers if needed before moving the app to the Trash. Use the package manager for packaged Linux installs and the uninstaller on Windows. |
| App updates | Done | Partial | Done | Planned | Planned | Code | Windows uses an installer. Phone distribution is separate. iPhone includes offline release notes in About Switchboard. |
| Page timings | N/A | N/A | N/A | Done | Done | Code | Settings shows recent page timings. Android measures when the page is composed, including saved results. Readings clear when you quit. |
| Codex details | Done | Done | Done | Done | Done | Code | Change approvals on restart for supported managed chats. Some Codex questions need Terminal. |
| Silk Compute accounts | Done | Done | Done | Done | Done | Code | Account setup requires a supported client. |
| Voice and dictation | Done | Done | Done | Done | Partial | Code | Desktop and iPhone have Talk on the board and in chats. Local speech supports slower replay. Desktop offers F6, F7 or F8. On Windows and Linux, speaking over a reply depends on the headset, echo cancellation and recognizer. You may need to repeat your words. Optional Board helper uses Claude Haiku on desktop and iPhone. Android Voice is new and has never been tried on a phone. It uses on-device English recognition on Android 12 or later and an installed offline voice. Calls end when you leave the app. Say “Let me talk” for a long message and “Okay go ahead” to finish. Check countdown cancellation, speech over replies and long pauses on two phones. |
| App links | Partial | Partial | Partial | Done | Done | Code | Open chat and Needs you links. Both phones can also open Usage and Computers. |
| Accessibility | Partial | Partial | Partial | Partial | Partial | Code | Full screen reader coverage still needs device checks. |
| Keyboard shortcuts | Done | Partial | Partial | Partial | Partial | Code | On iPhone use Command with Shift and a bracket to step through Chats and open tabs. Terminal modifiers differ. |
| Command palette and menus | Done | Done | Done | Partial | Partial | Code | Open Actions from Search or a chat for Jobs, Waiting work, Activity, Schedules, Connections and Provider setup when available. Android lists recurring schedules without an editor. |
| Claude Code subagents | Done | Done | Done | Done | Done | Code | Open a supported chat to see subagent text. Child chats have their own list. |
| Sub-chat trees | Done | Done | Done | Done | Partial | Code | Both phones can choose another agent for a sub-chat in the parent folder. Android uses the selected agent’s default model and effort. |
| Schedule a chat | Done | Done | Done | Done | Done | Code | Both phones list waiting work, start times when available, retry and folder approval. Android can queue work for a known offline computer. |
| Prepare a project | Done | Done | Done | Done | Done | Code | Review commands, missing tools, key names and account checks before running setup. |
| Carry on after sleep | Done | Done | Done | Done | Done | Code | Save after replies, mark work safe to repeat and choose which copy can push through Switchboard. [Direct Git pushes have limits](features/working-together.md#carry-on-when-a-computer-sleeps). |
| Projects | Done | Done | Done | Done | Done | Code | On Android choose Projects in Computers. Join or split folders, pick the Auto copy and compare project notes. Android stacks versions vertically. Saving one version leaves the originals alone. |
| Master jobs | Done | Done | Done | Done | Partial | Code | Start jobs, review plans, compare conflicts and open one draft for grouped issues. Android has fewer controls for changing limits and replacing a master. |
| Connections | Done | Done | Done | Done | Done | Code | Inspect the home route and relay file allowance. On paired phones save a route after the home computer confirms it. |
| Change model and effort | Done | Done | Done | Done | Partial | Code | Switch agents with a summary or the whole chat when offered. On Android choose a new model separately. Desktop and iPhone also show interrupted switches. |
| Model strengths and weaknesses | Done | Done | Done | Done | Done | Code | Tap the information button beside a model. Models without server notes have no button. |
| For you checklist | Done | Done | Done | Done | Done | Code | The list shows what needs a decision. Checking a private reminder sends nothing to the chat. |
| Install agents and sign in | Done | Done | Done | Done | Done | Code | On both phones review setup commands for several computers. Open the individual terminals to sign in. |
| Continue after a reset | Done | Done | Done | Done | Done | Code | On Android use Continue at reset on one stopped chat, or enable it for all your chats in Settings. Cancel in Waiting work. |
| Harbor | Done | Done | Done | Planned | Planned | Code | The ships and lighthouses belong to the desktop board. Phones have lists and project groups. |
| Chat icon customization | Planned | Planned | Planned | Planned | Planned | Code | Provider marks do not give a chat its own project icon or a selectable emoji. |
