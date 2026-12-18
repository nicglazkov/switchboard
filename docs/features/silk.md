---
description: Run Claude Code on Silk Compute's API, or another Anthropic-compatible API, as its own Switchboard account with an API key.
---

# Silk Compute

<p class="sb-meta">Last validated: Dec 16, 2026</p>

A Claude Code account in Switchboard can use Silk Compute's API in place of Anthropic's. It's still Claude Code,
in its own folder, set up the way Silk's own page does it: https://silkcompute.com/docs/claude-code. Chats on it
start, resume and run in the background like any other account.

## Add the account

On the computer, run:

```
python3 ~/.claude/switchboard/sb.py account add Personal --silk
python3 ~/.claude/switchboard/sb.py account key personal
```

The first line makes the folder, `~/.claude-personal`, and writes its `settings.json` as Silk's page shows:
the API address, Silk's models for the default, Fable, Opus, Sonnet and Haiku slots, and Silk's model list for
`/model`. The second asks for your Silk API key (typing is hidden). There's no sign-in page.

To tie a folder to it, so new chats there use Silk:

```
python3 ~/.claude/switchboard/sb.py account tie personal ~/silk-work
```

## Your key

The key goes into the computer's keychain and nowhere else. It's never in a file, a command line, a log or
`settings.json`. Instead, `settings.json` has an `apiKeyHelper` line that runs Switchboard's helper, and the
helper reads the key from the keychain each time Claude Code asks for it.

The account shows as signed in once a key is saved and Silk's API takes it.

## Usage

A Silk account has no 5-hour or weekly limits. Its usage page shows your credit balance and, when a plan is
active, how much of the plan is left and when it resets. Switchboard reads these from Silk's API.

A Silk account never runs into the hard limit, since there's no plan to count against. Switchboard never moves a
chat to another account when the balance runs low.

## Models

The model picker for a Silk chat lists the models Silk's API offers right now (its `GET /models`), asked about once
an hour and whenever you refresh the account. Each name is read from the model's id (`kimi-k3.1-pro` shows as
"Kimi K3.1 Pro"), so a model Silk adds shows up with a readable name the same day.

The account's model slots (default, Fable, Opus, Sonnet, Haiku and small fast) follow the list too. A slot you
haven't changed moves up to the newest model of the same family when Silk adds one. A slot whose model Silk stops
offering gets the closest model still listed, and the account's status says what changed for a week. A slot you
set yourself stays as you set it until Silk stops offering that model.

Silk's API has no web search or other Anthropic server tools, so those don't work in a Silk chat.

## Other APIs

Any other API that works like Anthropic's can be added the same way, with its own address:

```
python3 ~/.claude/switchboard/sb.py account add Work --base-url https://api.example.com
python3 ~/.claude/switchboard/sb.py account key work
```

Switchboard doesn't read a balance for these, so their usage page stays empty. That's not an error.

If you don't name the default and small fast models, both get the first model the API lists, once the API answers
with its list. They then follow the list the same way Silk's slots do. A model you set yourself stays as you set
it.

## Remove it

```
python3 ~/.claude/switchboard/sb.py account remove personal
```

This takes the key out of the keychain and the helper line out of `settings.json`. The folder and its chats stay.
