---
description: See the limits and reset times of every signed-in account across Claude Code, Codex, Silk Compute, Antigravity, OpenCode and GitHub Copilot, plus Claude extra usage, daily budget and the chats that used the most this week.
---

# Usage and budget

<p class="sb-meta">Last validated: Dec 27, 2026</p>

**Usage** is a panel in the Switchboard app that shows how much of every signed-in account's limits you've
used, across Claude Code, Codex, Silk Compute, Google Antigravity, OpenCode and GitHub Copilot. For Claude
plans, the Accounts window also shows extra usage, usage by product and by day, your daily budget and the
chats that used the most this week. The plan numbers cover your whole account, including what you use outside
Switchboard.

## How it works

Switchboard doesn't sign in to your Claude account and never reads your sign-in. Every number comes from
Claude Code on your own computers, in three ways.

**From each reply.** Claude Code's status line reports the 5-hour session and the week after every reply. Each
chat only knows what its last reply saw, so Switchboard takes the highest number any chat has seen in the
current window, because use only goes up until a window resets. After a reset, a limit shows **--** until the
next reply brings a number.

If your plan is reset early, the next usage report replaces the numbers seen before it. Today, the days and
the pace then count from the reset.

**From Claude Code's usage report.** The limits for one model, extra usage, the week by product and your
plan's name come from Claude Code's own usage report. One of your computers asks its Claude Code for it:

- Every 15 minutes while chats are replying, also chats in the background.
- Every hour otherwise.
- When you open the panel or select **Refresh**.

Asking uses none of your plan.

**From Google Antigravity.** On computers with Antigravity 1.5.28 or newer signed in, the helper runs
`agy usage --json` in the background at the same pace (every 15 minutes while active, every hour when idle).
Antigravity reports two separate model groups, **Gemini Models** and **Claude and GPT models**, each with its
own 5-hour and weekly limits. Switchboard keeps the two groups apart and converts the remaining fraction into
percent used. It keeps only the limit numbers, reset times and read time, never the full output or your
account's email address. If a computer goes offline or a read fails, the last numbers stay with their age
instead of dropping to 0%.

**Agents without usage reports.** OpenCode and GitHub Copilot don't report usage, so their rows say so in one
line.

**When there is nothing newer.** Numbers older than 10 minutes say how old they are. Past 2 hours there is no pace,
and numbers from before today don't count as today's. The `usage` tool in a chat then also says why, for example
that no computer that can ask for new ones is online.

**From the chats' history.** For **Most used this week**, the helper, the small program on each computer that
reports its chats to the home computer, adds up the tokens of every reply since the weekly reset, from the
history Claude Code keeps there.

## Open Usage

Select the usage chip at the top right of the window. The chip warns in amber when any account is close to a
limit (80% or higher) and turns red when any account is at its limit or blocked by the daily budget.

The panel lists every account of every agent: Claude Code, Codex, Silk Compute, Antigravity (one row per
computer), OpenCode and GitHub Copilot. Each row shows its limit meters, when each limit resets, how old the
numbers are when they are more than 10 minutes old, and how many chats run on it. An installed agent that is
signed out says so and has a **Sign in** button. At the bottom, **Add account** opens the add-account flow
and **Open Accounts** opens the Accounts window, where Claude accounts also show:

| Section | What it shows |
|---|---|
| **Plan limits** | A bar for each limit your plan has, how much is used, and when it resets, as a time and as how long from now: **Resets Tue 9pm, in 6d 20h**. The week also says **On pace for** and a percent. |
| **Extra usage** | Whether it is on, **Spent this month**, **Monthly limit**, **Left this month**, and **Balance** if you have a prepaid one. |
| **This week by product** | How the week splits between Claude Code, the Claude apps and the rest. |
| **This week by day** | A bar for each day since the reset, and under it how the **Last 4 weeks** ended. |
| **Most used this week** | The five chats that used the most since the weekly reset. |
| **Budget** | Today against your daily budget, and whether the hard limit is on. |

The line at the top says how old the numbers are. **Manage on claude.ai** opens your account's usage page,
which is where you change limits and extra usage. Switchboard only shows them. **Budget settings** in the
**Budget** section opens **Settings**, **Budget**.

## Read the limits

### The 5-hour session

The 5-hour session is a window that opens with your first message and resets five hours later. A window that
has ended reads as empty, and the next reply starts a new one. On a plan with no such window the panel says
**5-hour session: not reported on this plan.**

### The week

The week is your plan's main limit. Some plans also have a weekly limit for a single model. Reset times are
shown in the time zone of the device you're looking at. **On pace for** is where the week ends if you keep
using it at the same rate.

### The last four weeks

Under **This week by day**, **Last 4 weeks** shows where each of the past weeks ended. A new setup says
**History starts this week** until there is a past week to show.

In **This week by day**, today's bar turns amber over your daily budget and red at the hard limit. See
[Daily budget](features/daily-budget.md).

## Most used this week

**Most used this week** lists the five chats that used the most since the weekly limit last reset, biggest
first, each with its computer and its share. Select one to open it. The list updates every two minutes.

The tokens are weighted the way cost estimates are: reading from the cache 0.1, writing it 1.25 or 2, plain
input 1 and Claude's output 5. A chat's share is its part of everything Switchboard counted this week on all
your computers. See [What a chat costs](concepts/what-a-chat-costs.md).

- The shares are estimates, because your plan doesn't say what each chat took. They tell you which chats were
  the big ones. They aren't percents of your weekly limit.
- Only chats on your computers count. Chats in the Claude apps aren't in the list. **This week by product**
  shows those.
- A chat's subagents count as the chat, and so do the chats it replaced. A chat you resumed, started fresh or
  compacted is one row with what came before it.
- A chat that is no longer open on a computer is listed by name until the week ends, with nothing to open.
- An offline computer keeps the last numbers it sent, until the weekly reset.

## Daily budget

A daily budget is how much of the week one day should use. The default is 14.3%, a seventh of the week. When a
day reaches it, Switchboard tells you. See [Daily budget](features/daily-budget.md).

## Hard limit

The hard limit is off unless you turn it on. When a day reaches it, Switchboard blocks new messages and stops
background chats that are working. See [Daily budget](features/daily-budget.md#the-hard-limit).

## Limitations

- Numbers arrive with replies. With no chat replying, the 5-hour session and the week can be minutes or
  hours old. The top of the panel says how old.
- Each Claude Code account has its own numbers, week and budget. The usage panel shows every account across
  all agents; full daily history and budget controls live in the Accounts window. See
  [Accounts](features/accounts.md).
- Antigravity rows are shown per computer, named after the computer, even if the same Google account is signed
  in on more than one computer.
- Switchboard doesn't show when extra usage starts over, because Claude Code doesn't report a date.
- A day runs from midnight to midnight in the time zone of your home computer, the one of your computers that
  runs Switchboard itself.

## Troubleshooting

### The panel says No plan numbers yet

No chat has replied since the numbers were last cleared. They show after a chat's next reply. Select
**Refresh** to ask Claude Code for them now.

### Most used this week is empty after an update

After a Switchboard update, each computer reads this week's history once, a little at a time. The list can
take a few minutes to fill. The panel leaves out a computer whose helper is too old to count, and says so.

### The days are split at the wrong hour

The home computer counts days in its own time zone. If it runs in a different zone from you, set
`SWITCHBOARD_TZ` on it:

```text
SWITCHBOARD_TZ=America/Los_Angeles
```

Replace `America/Los_Angeles` with your time zone.
