---
description: Let Codex chats start with your Claude Code instructions, memory and skills, and Claude Code chats with your Codex ones, so you can switch agents in a folder without repeating yourself.
---

# Shared context between Claude and Codex

<p class="sb-meta">Last validated: Dec 24, 2026</p>

With **Share instructions between Claude Code and Codex** on, a Codex chat starts knowing what a Claude Code chat in the
same folder would know, and the other way around. You can start a chat with either agent in a folder and give it
the same request.

It's in **Settings**, **AI and agent settings**. It's off until you turn it on, and then applies on every
computer.

## What a Codex chat gets

- `~/.claude/CLAUDE.md`, the instructions you give Claude Code on every project.
- Each `CLAUDE.md`, `.claude/CLAUDE.md` and `CLAUDE.local.md` from the repository's top folder down to the
  chat's folder, and the files they pull in with `@path`.
- Rules in `.claude/rules`. A rule that only applies to some files is named with its pattern, and Codex reads
  it before changing such files.
- Claude Code's memory for the folder (its `MEMORY.md`), with the folder the notes are in. When you ask Codex to
  remember something there, it saves it the way Claude Code does, so the next Claude chat has it too.
  A git worktree uses its main project's memory, when that project lists the worktree as its own.
- A list of your Claude Code skills: the ones in `~/.claude/skills`, the folder's `.claude/skills`, the skills
  of the plugins you turned on, and the tools in your Switchboard library. Each comes with its description and
  where its `SKILL.md` is, so Codex can read and follow it. `/name` in a request means that skill, as it does in
  Claude Code.
- `~/.codex/AGENTS.md`, your own Codex instructions. A Switchboard Codex account has a folder of its own, so
  without this it wouldn't see them.

## What a Claude Code chat gets

- `~/.codex/AGENTS.md`.
- The `AGENTS.md` file Codex reads in each folder from the repository's top folder down to the chat's folder
  (`AGENTS.override.md` where there is one).
- A list of your Codex skills: `~/.agents/skills`, `~/.codex/skills` and the folder's `.agents/skills`. A
  skill with the same name as one of your Claude skills is left out.

## What's left out

- Files from outside the project. The project's `CLAUDE.md` files, its rules and the files they pull in with `@path`
  have to be inside the repository, or inside the chat's folder when there is no repository. Links are followed
  first, so a link to a file somewhere else is left out too. Your own `~/.claude/CLAUDE.md` can pull in files from
  your home folder.
- Files that can hold keys, by their name, such as `.env` and `~/.aws/credentials`. Not even your own
  `~/.claude/CLAUDE.md` brings those in.

  The chat gets the names of the files left out for these two reasons, and is asked to tell you.
- Anything the agent reads by itself. A `CLAUDE.md` that is a link to `AGENTS.md`, says the same thing, or only
  pulls it in with `@AGENTS.md` isn't sent twice.
- MCP servers. Their settings often hold keys, and those stay with the agent you set them up for.
- Claude Code's slash commands and agents, and Codex's own built-in skills.

## How it works

When a chat starts, Switchboard's hook for it reads these files from disk and adds them to the start of the chat,
as Claude Code and Codex both allow a hook to do. Nothing is copied, linked or changed, in your folders or in
either agent's settings, so turning the setting off leaves nothing behind. A chat started after you change a
file gets the new version.

The files go to the chat's model the same way its own instructions do: a Codex chat sends them to OpenAI, and a
Claude chat to Anthropic. Leave the setting off if you don't want your Claude instructions or memory sent to
OpenAI.

A long file is named instead of copied in. The chat is told to read it before starting work. A Claude Code chat
gets about 6,000 characters this way and a Codex chat about 30,000.

## Limitations

- It applies to chats with Switchboard's hooks: every Claude Code chat on a computer with Switchboard, and Codex
  chats on a Switchboard Codex account. A Codex you run yourself on `~/.codex` doesn't get it.
- Instructions come from the default Claude Code account (`~/.claude`).

## Keep instructions on one computer

After sharing a Markdown file, append `<!-- switchboard:local -->` to the exact shared text on the receiving computer. Put its own instructions after that marker. Leave everything before it unchanged. Preview the next share before applying it.

Switchboard keeps that section when updating the shared text. It refuses to use a marked file as the source for other computers. The home server still reads the file for comparison and backup. The agent using it can send it to its provider. Keep secrets out of the file.

## Review project notes yourself

Open **Project notes** on desktop or **Compare project notes** on iPhone. You can review notes from just one computer. If two agents have different versions of the same file, compare them before choosing one for the project. Switchboard leaves the original files alone.

The home computer keeps the copies you save. Saving a note does not change the agent’s instructions. Choose whether a copy is available across projects, in this project, or only in this project on the computer it came from. Removing all saved notes from a computer removes its saved copies across projects.

To quote a saved note, open the matching chat with an empty message box and choose **Add to empty draft**. Review the text before sending. Sending shares it with the chat’s agent.
