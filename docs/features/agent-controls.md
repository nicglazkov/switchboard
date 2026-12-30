# Controls reported by the helper

These are runtime capabilities advertised in `agent_features`. Check the computer's actual reply, installed version, operating system, account and selected model before offering a control. A missing capability on an older helper is unknown. Do not change the account or agent to make an action available.

Only rows with `new_chat` list all the New chat options. Older rows describe actions in existing chats. Keep the old form for those helpers. The `attach` action connects a terminal. File uploads use `new_attachments`.

| Runtime | Advertised controls |
|---|---|
| claude | new_chat, new_model, new_effort, new_mode, new_account, new_attachments, new_worktree, start, resume, fork, fresh, handoff, compact, stop, idle_stop, dismiss, rename, busy, transcript, summary, browse, search, relaunch, model_once, terminal, attach, keep, remote_link, continue, subagents, library, computer_use, chrome, cost, answer, interrupt |
| codex | new_chat, new_model, new_effort, new_mode, new_account, new_attachments, new_worktree, start, resume, fork, fresh, handoff, compact, stop, idle_stop, dismiss, rename, busy, transcript, summary, browse, search, relaunch, model_once, terminal, continue, library, chrome |
| antigravity | start, resume, stop, dismiss, rename, busy, transcript, browse, search, relaunch, continue, say, interrupt, model_once, answer, new_chat, new_attachments, new_name=Antigravity, new_model, new_effort |
| opencode | start, resume, stop, dismiss, rename, busy, transcript, browse, search, relaunch, continue, say, interrupt, model_once, answer |
| copilot | start, resume, stop, dismiss, rename, busy, transcript, browse, search, relaunch, continue, say, interrupt, model_once, answer |

See [platform support](../platforms.md) and [Codex parity](codex-parity.md). The Chrome entry describes a bridge. It makes no claim about ChatGPT browser features, account eligibility or cost. Those need separate verification.

When an adapter changes, update its row and run tests.test_adapters_173. Record live evidence separately from advertised support.

## Agent controls by app

Each cell reads **server / desktop / iPhone**. Y means the code has a path. C means an extra condition below applies. T means terminal input only. N means Switchboard has no such control. These are code paths, not live results. All require a compatible computer, helper and agent with the relevant settings and access. An offline computer or absent report leaves support unknown.

| Control | Claude Code | Codex | Antigravity | OpenCode | GitHub Copilot |
|---|---|---|---|---|---|
| Start | Y/Y/Y | Y/Y/Y | Y/Y/Y | Y/Y/Y | Y/Y/Y |
| Resume | Y/Y/Y | Y/Y/Y | C/C/C | C/C/C | C/C/C |
| Stop | Y/Y/Y | Y/Y/Y | Y/Y/Y | Y/Y/Y | Y/Y/Y |
| Message while working | Y/Y/Y | Y/Y/Y | Y/Y/Y | Y/Y/Y | Y/Y/Y |
| Interrupt a turn | Y/Y/Y | T/T/T | Y/Y/Y | Y/Y/Y | Y/Y/Y |
| Answer a question | C/C/C | T/T/T | C/C/C | C/C/C | C/C/C |
| Answer a permission request | C/C/C | T/T/T | C/C/C | C/C/C | C/C/C |
| Model | C/C/C | C/C/C | C/C/C | C/C/C | C/C/C |
| Effort | C/C/C | C/C/C | C/C/C | N/N/N | N/N/N |
| Permission mode | Y/Y/Y | C/C/C | N/N/N | N/N/N | N/N/N |
| Plan usage | C/C/C | C/C/C | C/C/C | N/N/N | N/N/N |
| Sign in | Y/Y/Y | Y/Y/Y | C/C/C | C/C/C | C/C/C |
| Install | Y/Y/Y | Y/Y/Y | Y/Y/Y | Y/Y/Y | Y/Y/Y |
| Start a sub-chat | Y/Y/Y | Y/Y/Y | Y/Y/Y | Y/Y/Y | Y/Y/Y |
| Hand work to another chat | Y/Y/Y | Y/Y/Y | Y/Y/Y | Y/Y/Y | Y/Y/Y |
| Search messages | Y/Y/Y | Y/Y/Y | Y/Y/Y | Y/Y/Y | Y/Y/Y |
| Upload files | Y/Y/Y | Y/Y/Y | Y/Y/Y | Y/Y/Y | Y/Y/Y |
| Voice conversation | C/C/C | C/C/C | C/C/C | C/C/C | C/C/C |

- Antigravity, OpenCode and GitHub Copilot use the Agent Client Protocol (ACP). Open a sleeping chat to read it. Send a new message to resume it. A message sent during work can wait for the next turn. Stop ends work. Interrupt asks to end the turn.
- Answer cards need an actual request from the agent and the corresponding answer setting. Reply to a question in ordinary text with a message. For Codex, use its terminal where available. Otherwise use the computer running it.
- Choose among the models and effort levels the computer reports for that account. A switch can require a restart. Next message only needs the helper's one-turn support. Managed Codex chats can change approval policy on restart. That never answers an open request.
- Usage needs a reading for the right account. Antigravity needs a verified Google identity for grouping. A sign-in or a missing reading tells you nothing about the remaining balance.
- ACP setup uses the computer's own sign-in or provider connection. Some steps finish in a terminal. Windows needs a helper with Windows Codex support. Antigravity model selection, OpenCode and GitHub Copilot require a supported platform. See [platform support](../platforms.md).
- A manual sub-chat can itself have children. This differs from the agent's built-in background workers. A handover starts a separate chat with context. It does not silently move accounts at a limit.
- Message search uses each computer's local index. Older helpers cover Claude Code and Codex only. Uploads put files on the chosen computer. The model may need tools to read them.
- Voice uses the app's microphone and speech support and the home server's chat controls. The agent receives messages. A spoken reply does not grant permission.

## If a switch fails

If a new chat reports a sign-in failure on its first turn, look for **Open original chat** on desktop or iPhone. This works with Claude Code, Codex, Antigravity, OpenCode and Copilot when the computer can identify the failure. Check both chats before sending anything again.

## Codex approvals on restart

On a managed Codex chat the server advertises `codex_approval` in the computer's features when its helper has both `codex_restart_approval` and `relaunch`. The agent must allow relaunch. The existing `/api/action` relaunch edit takes one `perm` choice at a time. The values `default`, `dontAsk` and `auto` mean ask first, skip actions that need approval and let Codex review within the workspace. An approval restart carries no message. Answer a pending question in the terminal first. The setting cannot answer a question.

## Workflow audit for 0.9.41

Read on 2026-12-27 against 8eb8d9fe and this working tree. The rows below describe Switchboard code paths. All are conditional on the selected computer. Installed versions, model limits, subscriptions, enterprise restrictions and live results remain unknown.

| Task | Desktop and iPhone | Runtime and access checks |
|---|---|---|
| Choose a model or effort | Check the selected agent's choices again after switching computers | A one-run override does not guarantee that a particular model accepts effort or a context size. |
| Continue work or recover a session | Check resume, transcript, relaunch and each history action separately | Preserve the account, runtime and working folder. A missing history entry may mean an offline helper. |
| Use a terminal, tools or background workers | Check terminal and worker grants independently | Session control does not confer shell, sandbox or delegation permissions. Verify the worker's account and grant. |
| Send files, images or voice | Check each client's input support and the receiving runtime | Text support alone establishes none of these. Check microphone consent on the client. |
| Share instructions | Review the file differences and target computers | Only permitted paths participate. Account files and tool grants stay local. |
| Check usage and budgets | Show unavailable when no figure is reported | A runtime cost estimate does not establish plan balance or an enterprise spending limit. |
| Browse from Claude or Codex | Check the selected computer's connector and the site's permission | The [Codex bridge](codex.md) starts Claude's MCP process for the run. The Chrome extension needs a matching Claude login. Review agent approvals and any bypass separately. |
| Use ChatGPT browser features or another provider | No equivalent established by this inventory | Verify native browser access separately. Do not assume a shared login, profile, tab scope or permission across browsers. |

For each release, record OS, client and CLI versions, provider, runtime, model, plan, sign-in method and managed policy separately. Compare the helper's reply with visible actions on both clients. With an approved test profile, try a synthetic file, a restricted site and two harmless tabs on the execution computer. Record which tabs were visible, which prompts appeared, where data went and whether denial stopped the operation. Repeat after disconnect and resume. Keep private prompts and profile identifiers out of the results. Link the official release notes and mark each result documented, verified, conditional, unavailable or unknown. Explain a missing control with the specific missing grant, tool or version when known.

## Release check after 0.9.41

Source review on 2026-12-27 at cddd51c4 plus these edits. **Documented** means recorded in linked docs. **Conditional** means the code has a path if all the checks pass. **Unavailable** means there is no such Switchboard path. **Unknown** means evidence is missing. Reserve **verified** for a run with the exact versions and account type recorded. No live results here. The links below are from the repository and were not refreshed in this review.

| Provider and runtime | Version evidence and OS | Model selection | Sign-in and plan |
|---|---|---|---|
| Anthropic, [Claude Code](https://code.claude.com/docs/en/changelog) | Conditional on helper probes on Mac, Windows and Linux. No single version proves all controls. | Claude choices from the server and selected account. Check effort for each model. | Check Claude sign-in or configured API provider separately. An API route can have separate billing. |
| OpenAI, [Codex CLI](https://developers.openai.com/codex/changelog) | Mac and Linux, Windows with codex_windows. The tool watch records 0.180.0 flags for exec and review only. | Use the selected Codex account's model and effort choices. Check fork and fresh separately. | Check Codex sign-in on the chat computer. A ChatGPT browser session proves no CLI entitlement. |
| Google, [Antigravity CLI](https://antigravity.google/docs/ide/extensions/acp/) | Helper minimum 1.5.28. 1.6.4 observations in agent/sb.py. On Windows, model and effort selection need a linked 0.9.50 node and a current server. The helper must report the available models. | Read the available models from agy. A model label does not change the runtime. | Check agy login and the applicable usage group. Quotas can differ within one login. |
| Configured provider, [OpenCode](https://opencode.ai/docs) | Helper minimum 2.6.7, Mac and Linux. | Check the provider and model pair through the adapter. | Provider authentication and billing are specific to that configuration. |
| GitHub, [Copilot CLI](https://github.com/github/copilot-cli) | Helper minimum 1.0.129, Mac and Linux. | Check the account's enabled models and adapter support. | Check GitHub sign-in, plan and organization policy. |
| Additional ACP servers, standalone web assistants | Unavailable as independent runtimes until registered. | Unknown. Never infer terminal, transcript or tool support from a model name. | Unknown. A compatible protocol gives no access by itself. |

All versions above are documented references or code thresholds. Installed versions and managed policy are unknown. Use the first table for the maximum actions, then apply server/fleet.py agent_controls, the computer's live agent_features and the session's own state. An explicit empty list disables those actions. For older helpers use only documented legacy paths. Show the reason when known, for example “This agent has no terminal” or “Connect the computer to check its models.”

### Where the browser runs

| Surface | Execution and login | Scope, approvals and fallback |
|---|---|---|
| [Claude in Chrome](https://claude.ai/chrome) | Conditional extension and native connector on the chosen Chrome computer. Check the extension login there. The chat computer can be different. | Check the intended browser profile, site permissions and visible tabs there. Diagnostics check connection status without reading profiles, cookies, history or sign-ins. They use no plan. Browser tool results can enter the chat. Review site access and agent permissions separately. |
| Codex in Switchboard | Conditional MCP bridge. agent/sb.py codex_chrome_flags launches Claude Code's Chrome server for that run. It leaves the Codex account config alone. | Same extension boundary. No local bridge flags if Claude Code is absent or held. Check the selected remote connector separately. Never switch profiles, use a different account or grant site access on failure. |
| ChatGPT browser features | Native product access is outside Switchboard. Account eligibility, device or remote execution and login requirements are unknown here. | Tab and profile isolation, confirmation rules, retention and managed restrictions need a separate vendor and live check. No automatic fallback from either CLI. |
| Other browser tools | A separately installed MCP server or native CLI tool needs its own probe. | Unknown scope. Until checked, leave access off and let the person provide a reviewed excerpt instead. |

### What to compare on the same task

All client entries are conditional. See the [platform table](../platforms.md) for OS differences. Each row needs a run with a normal account and one with the named restriction.

| Task | Desktop | iPhone | CLI or helper | Managed environment and failure check |
|---|---|---|---|---|
| Model, effort, context | New chat, model switch, context setting | New chat, switch, Chats and server | Check runtime choices, model_once and relaunch separately | Remove a model grant. Keep the draft and account. |
| Files and images | Attach or paste a path | Pick files or photos | Check access on the chat computer and model image support | Deny folder access. No partial send or silent upload elsewhere. |
| Voice | Local audio, shortcut interrupt on Windows and Linux | Phone audio or chosen plan route | Check message and interrupt support separately | Deny microphone access. Keep typing available. |
| Tools, sandbox, shared instructions | Library, permissions and shared context | Chat questions and shared context | Check tool grants, effective sandbox and instruction files | Deny a tool. No spoken permission, policy change or copied credentials. |
| Terminal and questions | Chat or Terminal on the same tab | Terminal for supported sessions | Terminal for Claude and Codex. ACP uses messages. | Remove terminal support. No keys go to a hidden process. |
| Delegation and background work | Sub-chats, schedules, job status | Chat tree and work status | Check worker identity, available actions and reporting | Reconnect during work. Keep one job and its questions visible. |
| Resume, history and search | History, transcript, earlier messages | History and chat search | Check browse, transcript, search and resume independently | Drop the connection during paging. Reject a late page from a replaced session. |
| Usage and budgets | Usage and daily budget | Usage and daily budget | Check provider figures for the selected account | Suppress a usage report. Missing is unknown, never zero. |
| Errors and recovery | Saved draft and delivery state | Saved draft and delivery state | Check the original request before retry | Lose the reply after acceptance. Verify one delivery or an explicit uncertain result. |

Use a synthetic folder containing notes.txt with a unique phrase, a small picture and a denied file. Ask for the phrase and picture description, then resume and find the phrase in History. For browser checks use two test profiles and a denied site. Record only a case ID, versions, capability row, policy class, expected result, observed result and status. Recheck after each adapter, CLI, client or policy change. Run the inventory test with the private document present and compare both clients against the narrowed rows before marking a case verified.

## Adding an agent (#170)

OpenCode is the reference path. Its helper owns program detection, the minimum version, sign-in status and the check that it will ask before running tools. Both apps use the same ACP start, message and transcript requests. History keeps the computer, chat ID and agent from the returned row. See the fake two-turn example in `tests/test_opencode.py`. The names, icons, setup instructions and supported systems still belong to the provider catalog in each client. Registering an adapter alone does not install a new provider in either app.

Use the selected computer's row in `agent_features`. An absent row leaves the older checks in place. A present row without `start` rules out this computer for a new chat, even with a signed-in account. Other chats and their history stay visible. Check again at dispatch because the helper can change while a start waits. A model picker requires a real adapter implementation. A sign-in is never evidence of permission to automate.

### Before enabling a new sign-in route

Record one decision per plan, client and use. Keep the provider's published terms link, effective date, relevant section, date checked and decision with the release review. Check interactive terminal use, ACP operation, delegated work, unattended starts and usage queries separately. Only enable uses the review confirms. If only terminal use is allowed, leave dispatch and scheduled work off. If the terms are unclear, leave the new route off. Recheck on a change of plan, sign-in mechanism or provider rules. Never copy sign-in data into the decision record.

| Route to check | Evidence still needed for #170 |
|---|---|
| Claude Code and Codex | Separate decisions for each provider's plans and each automated use of its own CLI |
| Antigravity | Which Google plans permit control through ACP and reading usage |
| OpenCode | Both the CLI rules and the selected model provider's plan for that sign-in |
| GitHub Copilot CLI | Plan and organization restrictions on ACP and unattended work |

This list records outstanding checks. No new sign-in route is enabled by this change.

## Control and recovery audit, 2026-12-28

Source baseline `0e54282d`. The version and browser tables above use repository evidence. Installed versions, current vendor terms, enterprise exclusions and live results remain unknown. No provider or new sign-in method was enabled in this review.

| Operation | Evidence from code | Conditional or unavailable behavior |
|---|---|---|
| Start and switch | `agent/sb.py` adapter registry, `server/fleet.py` agent_controls and allows_control, `server/server.py` handover | Check start for the target and relaunch for an existing chat. Keep the current chat visible. A missing row uses legacy checks. An empty row grants no agent actions. A one-message model change needs its own grant. |
| Sign-in before switching | CLI status, then the selected account's own control request if unclear | Claude Code can report usage windows. Codex can report the ChatGPT account type. Neither check sends chat text, uses a model turn or establishes that a particular model has quota. A locked keychain or missing result can leave sign-in unknown. |
| Google account | Antigravity CLI, one sign-in per computer | No verified second profile. Use the CLI for sign-in and ACP for chats. Version checks use 1.5.28 as the compatibility floor. The exact introduction of usage and updates during open chats still need confirmation. |
| Answers | Exact request ID and agent choices, or a Switchboard question with its own ID | Native Codex terminal prompts have no supported external answer handle here. Open the actual terminal. An external terminal stays on its computer. Never turn an approval into a new message. |
| Android | Machine.agentFeatures, SessionAction.menu, ChatFeed, NotYet | The menu and question checks use the selected computer's row. The native Android terminal cannot write to ACP chats. A transcript, provider icon or model name does not establish write access. |
| Live reply | Background Claude Code JSONL, Codex rollout records, ACP transcript | Text becomes available at each complete record. If the program writes only a final message, only that message appears. Token deltas inside unfinished records are unavailable. No terminal text is guessed. |

### Reconnect and latency

An app that can follow replies requests `after=<end>&follow=1` for that computer and chat. Commit the returned end only after applying the page. Keep reading while newer is true. If a read is lost, repeat it from the last committed end. The replay may include more records. A longer prefix-compatible text with the same ID extends its row. Older clients retain tail paging. A server or helper without follow support can still reset after a long interruption.

Use `scripts/checks/live.py --issue 232` with an explicit test computer, home origin and agent. Start with `--dry-run`. A live run needs approval and uses plan allowance. Repeat for Claude and Codex on Wi-Fi and through a confirmed relay. Record route, client, OS, CLI version, sample count, median, maximum and working_at_first_text. The timer includes dispatch, board reads and polling. It measures time to first readable text. It cannot establish when a word appeared on screen. For that, separately compare a recorded synthetic reply against the visible app. Drop the connection in the middle, then compare the whole reply with the final transcript.

Run the adapter inventory check after changing a control. Repeat the same synthetic start, message, question, denial, stop, resume and history checks with one capability removed at a time. Recheck the client against the actual server response. Keep a disabled choice unavailable and explain the missing support without choosing a replacement account.

## Client checks for 0.9.56

Source review on 2026-12-29. The runtime table above describes the maximum controls. Check the actual reply again when the computer reconnects. Test with a missing row, an empty row and a row that lacks only the action under review. Keep the same account and model throughout each trial.

| Surface | What the source establishes | What needs an independent check |
|---|---|---|
| Desktop | The action menu reads per-agent controls. A supported terminal can show the agent's own prompts. | Compare enabled actions to the helper reply, including after an upgrade. |
| iPhone and Android | Both can change views for terminal-backed chats, submit messages and open supported question cards. Android can start a child with the selected agent's defaults. | Compare keyboard and touch, one-turn effort, file upload, spoken interruption and recovery after backgrounding. |
| CLI | Each adapter launches or contacts its own runtime. A model's name alone does not select the runtime, sandbox or context size. | Record the actual CLI version, model, context report, permissions, plan class and the available tools. |
| Managed deployment | A personal home configuration supplies no evidence of company policy support. | Verify user roles, audit records, retention, tool restrictions and denied operations in a separately approved environment. |

For each browser case record the browser product and version, extension and connector versions, execution location, selected profile, allowed tab, denied site, login state, approval owner and observed fallback. Use disposable pages and record only synthetic results. Test the native ChatGPT experience separately from the Claude extension and the Codex bridge. A working bridge says nothing about native browser tools. Record the official source and date checked for each plan claim. All three live comparisons remain open.
