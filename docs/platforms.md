# Platform support

This table describes the source tree after 0.9.41. It does not promise a download or a release date.
See [The apps](apps.md) for availability. Phone clients control chats running on computers.

**Done** means the main action is implemented. **Partial** means controls or coverage differ.
**Planned** means the client lacks the feature today and has no promised delivery date.
**N/A** means the named system facility does not apply. **Code** records source review only.
Use **Tried** only with a platform, build and result in the notes.

| Feature | Mac | Windows | Linux | iPhone | Android | Check | Scope |
|---|---|---|---|---|---|---|---|
| Board by state | Done | Done | Done | Partial | Partial | Code | Phones group chats in a list. |
| Chat states | Done | Done | Done | Done | Partial | Code | Android shows fewer agent details. |
| Chats sent by agents | Done | Done | Done | Done | Done | Code | Expand a group to see its chats. |
| Move to my chats | Done | Done | Done | Done | Planned | Code | Sent tasks only. The server must support takeover. |
| Separate windows and pinned tabs | Done | Done | Done | Partial | Planned | Code | Manage chat on iPhone can edit shared groups and stars. Separate windows are desktop only. |
| New chat | Done | Done | Done | Done | Partial | Code | Android has fewer start options. |
| Automatic computer choice | Done | Done | Done | Done | Done | Code | The server picks an available computer. |
| Claude Code | Done | Done | Done | Done | Done | Code | Run Claude Code on the computer that holds the project. |
| Start Codex | Done | Done | Done | Done | Planned | Code | Windows needs a native Codex installation. |
| Folder trust | Done | Done | Done | Done | Partial | Code | Android has fewer setup controls. |
| Start fresh or resume | Done | Done | Done | Done | Partial | Code | Choices depend on the chat. |
| Handoff to another computer | Done | Done | Done | Done | Partial | Code | Available context depends on the receiving agent. |
| Fork a chat | Done | Done | Done | Done | Planned | Code | Requires an agent that can copy the conversation. |
| Stop and dismiss | Done | Done | Done | Done | Done | Code | Actions depend on the chat state. |
| Rename a chat | Done | Done | Done | Done | Planned | Code | Names are saved on the server. |
| Link related chats | Done | Done | Done | Done | Planned | Code | Threads keep earlier chats together. |
| Send messages | Done | Done | Done | Done | Done | Code | The computer running the chat must be reachable. |
| Composer shortcuts | Partial | Partial | Partial | Partial | Partial | Code | File mentions and model choices vary by agent. |
| Attach files | Done | Done | Done | Done | Done | Code | File pickers vary by system. |
| Question cards | Done | Done | Done | Done | Partial | Code | Some questions still need the terminal. |
| Permissions and plans | Done | Done | Done | Done | Partial | Code | Requires a matching prompt. |
| Chat terminal | Done | Done | Done | Done | Done | Code | Requires the hub and a terminal-backed chat. |
| Local shell tabs | Done | Partial | Done | N/A | N/A | Code | A phone cannot run the desktop shell host. |
| Terminal appearance | Done | Done | Done | Done | Done | Code | Size and color controls vary by client. |
| Transcript | Done | Done | Done | Done | Done | Code | History depends on the agent's saved messages. |
| Browse files | Done | Done | Partial | Done | Planned | Code | Linux pickers need a desktop portal. |
| History and threads | Done | Done | Done | Done | Planned | Code | The server indexes chats on connected computers. |
| Search chats | Done | Done | Done | Done | Done | Code | Search coverage depends on the computer's index. |
| Compact a thread | Done | Done | Done | Done | Planned | Code | Requires a supported agent. |
| Account management | Done | Done | Done | Partial | Planned | Code | Phone sign-in options are limited. |
| Choose an account | Done | Done | Done | Done | Planned | Code | Choose from accounts on the selected computer. |
| Usage | Done | Done | Done | Done | Partial | Code | Android has fewer account details. |
| Daily budget | Done | Done | Done | Done | Planned | Code | The server enforces the configured limit. |
| Cold chat warning | Done | Done | Done | Done | Done | Code | Review held messages before sending. |
| Library | Done | Done | Done | Done | Planned | Code | Manage reusable tools and versions. |
| Library secrets | Done | Partial | Partial | Done | Planned | Code | Windows and Linux may show a command to run. |
| Attach a tool | Done | Done | Done | Done | Planned | Code | Availability depends on the chat. |
| Server notes | Done | Done | Done | Partial | Planned | Code | Phone screens show fewer details. |
| Shared agent context | Done | Done | Done | Done | Planned | Code | On iPhone open Settings, then Chats and server. |
| Context window settings | Done | Done | Done | Done | Planned | Code | On iPhone open Settings, then Chats and server. |
| Idle cleanup | Partial | Partial | Partial | Partial | Partial | Code | On iPhone set idle and leftover command waits in Chats and server. |
| Notifications | Partial | Partial | Partial | Done | Planned | Code | Desktop needs a running app. iPhone needs push setup. |
| Alert choices | Partial | Partial | Partial | Done | Planned | Code | iPhone offers separate switches. |
| Widgets | Planned | Planned | Planned | Done | Planned | Code | The widget extension ships with the iPhone app. |
| Desktop status item | Done | Done | Done | N/A | N/A | Code | Phones have no desktop tray. |
| Live Activities | N/A | N/A | N/A | Done | Planned | Code | This uses an iPhone system feature. |
| Pairing | Partial | Partial | Partial | Done | Done | Code | Phones can scan a code. |
| Find or host a server | Done | Done | Done | Partial | Partial | Code | Phones connect to a home computer. |
| Remove paired devices | Done | Done | Done | Done | Planned | Code | Managed through the home computer. |
| Add a computer | Done | Done | Done | Done | Done | Code | Requires a reachable helper. |
| Computer settings | Done | Done | Done | Partial | Planned | Code | Phone setup options are limited. |
| Connect away from home | Done | Done | Done | Done | Done | Code | Pair devices first. |
| Change home computer | Partial | Partial | Partial | Planned | Planned | Code | Setup and recovery still require desktop steps. |
| Server settings and updates | Done | Done | Done | Partial | Partial | Code | iPhone can check and install an offered server update. Use desktop for maintenance. |
| Appearance and text size | Done | Done | Done | Done | Partial | Code | Android has fewer themes. |
| Chrome integration | Done | Done | Done | Partial | Planned | Code | Claude Code and the Codex bridge use Claude in Chrome. |
| Computer use settings | Done | Done | Done | Planned | Planned | Code | Depends on the agent and operating system. |
| App updates | Done | Partial | Done | Planned | Planned | Code | Windows uses an installer. Phone distribution is separate. |
| Codex details | Done | Done | Done | Done | Partial | Code | The available controls differ from Claude Code. |
| Silk Compute accounts | Done | Done | Done | Done | Planned | Code | Account setup requires a supported client. |
| Voice and dictation | Done | Done | Done | Done | Partial | Code | Audio routes vary by OS. Android dictation has fewer controls. |
| App links | Planned | Planned | Planned | Done | Partial | Code | Phone link handling varies by destination. |
| Accessibility | Partial | Partial | Partial | Partial | Partial | Code | Full screen reader coverage still needs device checks. |
| Keyboard shortcuts | Done | Partial | Partial | Partial | Partial | Code | Terminal modifiers and hardware keyboards differ. |
| Command palette and menus | Done | Done | Done | Partial | Partial | Code | Phones offer contextual menus. |
| Sub-chat trees | Done | Done | Done | Done | Partial | Code | Android has fewer management controls. |
| Schedule a chat | Done | Done | Done | Done | Planned | Code | The server holds the start request. |
| Projects | Done | Done | Done | Done | Planned | Code | Group related folders across computers. |
| Master jobs | Done | Done | Done | Done | Planned | Code | Review progress and waiting workers. |
| Connections | Done | Done | Done | Done | Planned | Code | Inspect the route to a paired computer. |
| Change model and effort | Done | Done | Done | Done | Planned | Code | Only supported choices are offered. |
| Antigravity | Done | Done | Done | Done | Planned | Code | Windows computers need the node. |
| OpenCode | Done | Planned | Done | Done | Planned | Code | Run on Mac or Linux. iPhone controls a remote chat. |
| GitHub Copilot | Done | Planned | Done | Done | Planned | Code | Run on Mac or Linux. iPhone controls a remote chat. |
