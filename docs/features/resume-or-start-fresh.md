---
description: Two ways back to a quiet chat. Resume reopens it as it is; Start fresh carries on in a new chat from a summary. What each does, what each costs, and which one Switchboard suggests.
---

# Resume or start fresh

<p class="sb-meta">Last validated: Nov 22, 2026</p>

This page explains the two ways back into a Claude Code chat you haven't used for a while, and how to choose
between them. **Resume** reopens the chat as it is, with its whole history. **Start fresh** writes a summary of
the chat and carries on in a new chat that starts from that summary.

The choice matters once a chat has gone cold, which means Claude no longer keeps a ready copy of it and your
next message reads all of it again. For a long chat, that one message can cost more than a whole new chat.
Switchboard shows both costs before you choose. See [Warm and cold](../concepts/warm-and-cold.md).

## How it works

Resume changes nothing about the chat. If the chat is warm, the next message is cheap. If it is cold, the next
message reads all of it again.

<figure class="sb-fig" markdown="0">
--8<-- "docs/diagrams/fresh-resume.svg"
<figcaption>Figure 1(a). Resume keeps everything, and a cold chat pays for all of it once more.</figcaption>
</figure>

Start fresh opens a new chat in the same folder. The new chat reads only what every new chat reads, plus the
summary. The old chat isn't deleted. It moves to **Replaced**, where you can still resume it.

Claude Code doesn't run background chats in your home folder itself. A chat from there starts in your Claude folder and
shares the home folder's memory. If that folder already has a memory of its own, Switchboard says so before it starts
anything. Start fresh once more to go on without the home folder's memory.

<figure class="sb-fig" markdown="0">
--8<-- "docs/diagrams/fresh-start.svg"
<figcaption>Figure 1(b). Start fresh replaces the history with a summary. The cost no longer depends on how
long the old chat was.</figcaption>
</figure>

The numbers in both figures are estimates for one cold chat of 180k tokens. For how they are worked out, see
[What a chat costs](../concepts/what-a-chat-costs.md).

### The summary

Claude writes the summary on the chat's own computer, from a condensed copy of the chat. The condensed
copy holds your messages, text you pasted, Claude's replies and the names of the tools it used. It leaves out
what the tools returned.

A summary is 500 to 900 words, and never more than 1,000. It has seven parts:

| Part | What it holds |
|---|---|
| Goal | What you are trying to get done. |
| Standing instructions from the user | Every rule, preference, approval and refusal that still applies. |
| Decisions made | What was settled, and why. |
| Current state | What is done, and where it is. |
| Open threads and next steps | What was in progress or promised. |
| Gotchas | What went wrong, and how to avoid it. |
| Key files and places | Where the new chat should look first. |

The new chat loads the summary with its first message. If a summary is still too long to load that way, the
new chat gets it without its least needed parts and is told where the whole summary is. The goal and your
standing instructions are never left out.

After the summary, Switchboard adds two things itself: a list of your instructions, word for word, and where
the old chat's full history is kept. Claude can search that history when the summary is missing a detail.

### What Switchboard suggests

A chat's details mark one of the two as **Suggested**. The first row that applies decides:

| The chat | Suggested |
|---|---|
| Is working | Nothing. Open its terminal to watch or steer it. |
| Has a message held by [the cold chat guard](cold-chat-guard.md) | Start fresh. |
| Is warm | Resume. You only pay for your new message. |
| Is within a tenth of where Claude Code compacts it (shortens it on its own) | Start fresh. With chats compacting at 300k, that is from 270k. |
| Is cold | Whichever costs less. Under 80k tokens that is always Resume. |

Where chats compact is a setting. See [Settings](../settings.md#context-window).

## Use Resume or Start fresh

The chat's computer has to be online. See [Add your computers](../machines.md).

### Open the chat's details

Select the chat on [the board](../board.md), the app's main view of every chat. Its details show **Start fresh**
and **Resume** with a line under each that says what it does and what it costs. **How is this estimated?** shows
the numbers behind the costs.

### Resume the chat

Select **Resume**, or press ++r++ with the chat selected. In a chat's menu the same action is **Start**.
When you open a sleeping chat, Switchboard asks whether to start it. See
[Start a sleeping chat](tidy-up.md#start-a-sleeping-chat).

### Start the chat fresh

Select **Start fresh**, or press ++f++. Switchboard asks you to confirm and says what the fresh start costs.
Writing the summary takes about a minute. The new chat has the old chat's name with "(part 2)" added.

If Claude is still replying, Switchboard asks whether to start fresh when the reply finishes, or now, which
stops the reply.

**Start fresh** is also on the strip above a chat's terminal, beside the cache. It isn't there while Claude is
working. See [Terminals](../terminals.md).

## Change who writes the summary

Opus writes the summaries unless you change it. To change it, open **Settings**, then **Chats**, and under
**Summaries** set **Who writes them** to **Sonnet**. Sonnet is quicker and uses less of your plan. Opus writes
the most careful summaries.

## What a chat keeps

Both Resume and Start fresh keep what the chat ran with: its model, effort, permission mode, extra folders,
agent, extra instructions and Chrome setting. A star on the chat follows it into the new chat.

## Limitations

- A summary is shorter than the chat. Details that didn't make it into 900 words are only in the old chat.
  Claude can read them there, but it has to go and look.
- Tool output isn't summarized. What a command printed or a file contained reaches the summary only through
  what you and Claude said about it.
- The costs are estimates. They use API price ratios, and your plan may count tokens differently.
- **Start** is greyed out on a chat that is still running, because that chat is already open. Open its
  terminal instead, or answer it on its own computer if it runs in a terminal there.
- Start fresh saves on single messages and doesn't change much across a whole week. Measured over a month, it
  saved about 1.2% of all usage, or about 4% counting later replies.
