# Controls reported by the helper

These are runtime capabilities advertised in `agent_features`. Check the computer's actual reply, installed version, operating system, account and selected model before offering a control. A missing capability on an older helper is unknown. Do not change the account or agent to make an action available.

| Runtime | Advertised controls |
|---|---|
| claude | start, resume, fork, fresh, handoff, compact, stop, idle_stop, dismiss, rename, busy, transcript, summary, browse, search, relaunch, model_once, terminal, attach, keep, remote_link, continue, subagents, library, computer_use, chrome, cost, answer, interrupt |
| codex | start, resume, fork, fresh, handoff, compact, stop, idle_stop, dismiss, rename, busy, transcript, summary, browse, search, relaunch, model_once, terminal, continue, library, chrome |
| antigravity | start, resume, stop, dismiss, rename, busy, transcript, browse, relaunch, continue, say, interrupt, model_once, answer |
| opencode | start, resume, stop, dismiss, rename, busy, transcript, browse, relaunch, continue, say, interrupt, model_once, answer |
| copilot | start, resume, stop, dismiss, rename, busy, transcript, browse, relaunch, continue, say, interrupt, model_once, answer |

See [platform support](../platforms.md) and [Codex parity](codex-parity.md). The Chrome entry describes a bridge. It makes no claim about ChatGPT browser features, account eligibility or cost. Those need separate verification.

When an adapter changes, update its row and run tests.test_adapters_173. Record live evidence separately from advertised support.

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
