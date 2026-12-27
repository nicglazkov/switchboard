---
description: Set how much of your weekly Claude limit one day should use, get told when a day goes over, and optionally stop new messages at a hard limit.
---

# Daily budget

<p class="sb-meta">Last validated: Nov 22, 2026</p>

The daily budget is how much of your weekly Claude limit one day should use. Switchboard tells you when a day
goes over it, so you see a heavy day on the day it happens. A separate hard limit, which is off unless you turn
it on, blocks new messages and stops background chats when a day goes too far. This page covers setting both.

## How it works

The budget is a percent of your weekly limit per day. The default is 14.3%, which spreads the week evenly over
seven days. Switchboard works out what today has used from the weekly number Claude Code reports.

When a day reaches the budget:

- The **Budget** section of **Usage** says **Over budget**.
- Each chat mentions it to you once that day, then carries on.

The budget doesn't block anything.

In the last 48 hours before the weekly reset, the budget loosens, so you can use what earlier days saved. A day
may then use whatever the week has left, divided by the days left, when that is more than the budget. Before
those 48 hours, the budget is exactly what you set.

A **5-hour cap** does the same for the 5-hour window. It's off unless you set one, it never loosens, and it
clears when the window resets.

### The hard limit

The hard limit is a second, higher line, and this one blocks. When it's on and a limit is reached:

- Switchboard blocks new messages in every chat, with a line in the chat that says why and how to lift it.
- It stops background chats that are working, once that day. Open a stopped chat to start it again.
  If a chat can't be stopped, the notification says so.
- It leaves chats that are open in a terminal on their own computer running, and blocks their next message.
- Your iPhone gets **Hard limit hit**, if notifications are set up.

The hard limit has a **Daily limit** and an optional **5-hour limit**. The daily limit loosens in the last 48
hours of the week the same way the budget does. The 5-hour limit never does.

## Set a daily budget

### Prerequisites

At least one chat has to have replied this week, so Switchboard knows your weekly number.

### Set the daily budget

1. Open **Settings**, then **Budget**. **Budget settings** in the **Usage** panel, which opens from the **Week**
   meter, goes to the same place.
2. Turn on the switch beside **Daily budget**.
3. Set the number with the − and + buttons. It is a percent of the week per day, from 0.1 to 100.

### Set a 5-hour cap

In the same group, turn on **5-hour cap**. It starts at 50% of the 5-hour window, and − and + change it. On a
plan that reports no 5-hour window, the cap can't be checked, and Settings says so.

## Turn on the hard limit

In **Settings**, under **Budget**, turn on **Hard limit**. Two more lines appear:

| Line | What it is | Starts at |
|---|---|---|
| **Daily limit** | A percent of the week per day | 20% |
| **5-hour limit** | A percent of the 5-hour window. It's off until you turn it on | 80% |

Set the daily limit above the daily budget, so you get the warning before the block.

## Lift the hard limit for a day

When the hard limit has been reached, **Settings**, under **Budget**, says **Hard limit reached**. Select
**Lift for today**. New messages go through again until midnight on your home computer, the one of your
computers that runs Switchboard itself.

**Undo** turns the limit back on. New messages are blocked again, but Switchboard doesn't stop any more
background chats that day.

## Continue a chat at the reset

A chat that stopped at your plan's limit, or at your own hard limit, can carry on by itself later. In the desktop app:

1. Click the chat. Its details say **Paused at a usage limit**, and when that limit resets.
2. Select **Resume when the limit resets**.

The chat then carries on once, on the same account, after the reset. The details say what it waits for, and **Cancel**
takes it back. If you send the chat a message yourself before that, it doesn't carry on a second time.

- Your budget still counts. When today's budget is used up, the chat waits until tomorrow and says so.
- When many chats wait, a few carry on at a time.
- Its computer has to be on. If it's off at the reset, the chat waits for it.
- A chat that is open in a terminal can't be continued this way. Close it there first.

To do this for every chat of yours, open **Settings**, then **Budget**, and turn on **Continue my chats after a plan
limit resets**. It's off unless you turn it on. Chats that another chat started aren't included.

At a plan's own limit this works for Claude Code chats. Other agents are only covered at your hard limit.

## Turn off the budget

In **Settings**, under **Budget**:

- Turn off **Hard limit** to stop Switchboard from blocking anything.
- Turn off the switch beside **Daily budget** to stop the over-budget notes. **Usage** then says **No daily
  budget**.

## Limitations

- Switchboard learns today's use from each reply, so it notices a limit at the next reply after you cross it.
- Use in the Claude apps counts toward the week, but Switchboard can't block or stop anything there.
- While the hard limit is reached, a prompt fired by a schedule is blocked like one you type. Reports from
  background tasks and subagents still go through, so work already under way can finish. The guard follows a
  different rule: see [The cold chat guard](cold-chat-guard.md).
- If your plan is reset early, the day counts from the reset. Switchboard sees it at its next usage report, within
  15 minutes while chats reply and an hour otherwise, or when you select **Refresh** in **Usage**.
- A day follows the home computer's clock. See [Usage and budget](../usage.md#troubleshooting).

## Troubleshooting

### A chat says the hard limit blocked my message

The line in the chat names the limit that was reached and today's number. To go on, select **Lift for today**
in **Settings**, under **Budget**, or wait until tomorrow. For the 5-hour limit, wait for the window to reset.

### The 5-hour cap does nothing

Your plan may not report a 5-hour window. Settings then says **Your plan reports no 5-hour window right now, so
this cannot be checked.**
