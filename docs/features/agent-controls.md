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
