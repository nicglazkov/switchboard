# Codex vs Claude Code parity (#177)

This table shows what Codex supports in Switchboard and where it differs from Claude Code.

| Feature | Status for Codex | Details / Reason |
|---|---|---|
| Start | Supported | `codex_start` on macOS, Linux, and Windows (with `codex_windows`). |
| Resume | Supported | `rpc_codex` `resume` (reattaches tmux or resumes by session id). |
| Fork | Supported | `rpc_codex` `resume` with `fork: true` (`codex fork`). |
| Start fresh | Supported | `rpc_codex` `fresh` (writes a secret-masked handoff note, stops idle old run, launches a fresh Codex chat in the same folder with the same account and options). |
| Send a message | Supported | Terminal and first/resume prompt; chat page sends on asleep/stopped chats. |
| Answer a question or prompt | Partial (terminal) | Codex `PermissionRequest` hook detects waiting and `needs`, but Codex CLI has no out-of-band permission-answer API like Claude's `asks`/`answer` hook; answer in the terminal. |
| Permission modes | Supported at start/relaunch | Choose approvals and sandbox at start. Change approvals in the desktop inspector or on iPhone in Chat details. Switchboard waits for idle and resumes the same chat. A bypassed chat needs a new start to choose approvals. |
| Model and effort switch | Supported | Same model switch panel and one-message switch (`when: "once"`, #176); Codex CLI has no live `/model` RPC so Switchboard relaunches cleanly and tracks interrupted switches durably. |
| Compact one chat | Supported | `rpc_codex` `compact` writes a secret-masked handoff note and starts a fresh Codex chat. |
| Compact a whole History thread | Supported | `rpc_codex` `compact` with `pieces` combines thread notes into a new Codex chat. |
| Usage (plan limits) | Supported | `account_usage` and `Stop` hook limits. |
| Hard budget limit | Supported | `codex_budget_stop` and prompt-hook guard. |
| Cost estimate and spend | Not available (omitted) | Codex transcripts report token counts without dollar pricing, so Switchboard hides dollar cost rather than guessing. |
| Cache state | Partial | Fixed 30 min window for supported GPT-5 models; Codex does not report exact cache TTLs. |
| History browse and search | Supported | `codex_browse_meta` + `GET /api/browse?agent=codex` (#174). |
| Search what was said | Supported | `rpc_search` (`GET /api/search?agent=codex`). |
| Chat page (transcript), summary, report | Supported | `codex_items` with tools and diffs, `codex_summary`, `rpc_report` (#174). |
| Rename | Supported | `rpc_codex` `rename` updates runs, external records, and names store. |
| Handoff | Supported | `rpc_codex` `handoff` and `handoff_text` write and read `0600` masked handoff notes. |
| Move to another computer | Supported | `move_whole` and `handoff`/`handoff_text` move Codex chats across computers, and `#628` handover moves between Claude, Codex, and ACP. |
| Shared context from the other agent | Supported | `setup_shared_context` shares `CLAUDE.md`, rules, memory, and skills into Codex. |
| Accounts | Supported | Default `~/.codex` (`codex_default`) plus added Codex accounts. |
| Library tools | Supported (read + MCP) | `library` MCP tool is exposed in `CODEX_TOOLS` and shared skills load via `setup_shared_context`; Claude `--plugin-dir` bundles are Claude-specific. |
| Switchboard MCP tools | Supported | `CODEX_TOOLS` exposes `machines`, `run_on`, `start_chat`, `tell_chat`, `tell_parent`, `check`, `tasks`, `stop_task`, `user_todo`, `workers`, `run_cmd`, `usage`, `continue_on`, and `library` via per-run `-c mcp_servers.switchboard...` flags without touching `config.toml`. |
| Computer use | Not available | Computer-use MCP is Claude Code's built-in tool; Codex CLI has no equivalent built-in desktop control mode. |
| Claude in Chrome | Bridge implemented | Per-run `claude_in_chrome` MCP server flag. A warning appears if the requested bridge was left out of the launch. Page actions, approvals and billing remain unverified. |
| Terminal | Supported | Managed tmux on macOS/Linux and native helper PTY on Windows. External terminal chats started outside Switchboard are read-only because Switchboard does not own their PTY. |
| Paired-device roster (`own`) | Supported | `rpc_own` includes Codex rows alongside Claude rows when Codex accounts are configured. |
| Cleanup / idle stop | Supported | `codex_idle_refusal` and `Reaper` idle stop (`sleep_check`). |
| Auto computer pick | Supported | `Auto.route(..., agent="codex")` and `POST /api/new` with `machine: "auto", agent: "codex"` pick an online computer with Codex ready using rules (never sending Codex prompts to Claude). |

## Answering Codex prompts

Open Terminal for command approval, permission to change files, sandbox exceptions,
folder trust, sign-in and interactive choice menus. A waiting notice can tell you
what Codex needs. It does not give Switchboard a request ID that Codex will accept
with a decision. Switchboard cannot safely replay a decision as keystrokes.
Send ordinary text only when the chat is ready for a message. If a prompt opens before a message
can restart the chat, answer in Terminal and review the message before sending again. The message
ID prevents a repeat of the same accepted message. It cannot identify a Codex permission request.
