# Contributing

Thanks for helping with Switchboard. We welcome bug reports, fixes and small features.
For a larger change, open an issue first so we can agree on an approach.
Please report [security problems privately](https://github.com/nicglazkov/switchboard/security).

## Where to start

- `server/` and `agent/` are Python 3.9+, with no packages beyond the standard library. `agent/sb.py` is the
  helper that runs on each computer.
- `native/` is a Rust workspace: `sb-core` (models, rules, the HTTP client; no UI), `sb-desktop` (the app, built
  with [GPUI](https://www.gpui.rs)), `sb-hub` (terminals and linked computers), `sb-node` (links a computer to
  the hub), `sb-link` (device keys and pairing), `sb-mobile` (the same for the phone apps), `sb-install` (the
  installer) and `sb-scene` (the moving picture in setup).
- [How the pieces fit](https://nicglazkov.github.io/switchboard/architecture/) (`docs/architecture.md`) explains how
  the pieces talk to each other.

## Check your change

Run these commands from the repository root.

```sh
python3 -m unittest discover -s tests -t .
(cd native && cargo test --workspace --locked)
```

Before you send a change, check formatting, warnings and private details.

```sh
(cd native && cargo fmt --all --check && cargo clippy --workspace --locked -- -D warnings)
python3 scripts/public/leakscan.py .
```

CI runs the same checks on macOS and Windows.

## Build the app

```sh
(cd native && cargo build --release --locked -p sb-desktop)
```

On Linux you need the GPUI system packages (`libxkbcommon-dev`, `libvulkan-dev`, `libwayland-dev`,
`libx11-xcb-dev`, `libfontconfig-dev`).
[Building and releasing](https://nicglazkov.github.io/switchboard/building/) covers release builds, installers
and signing. Signing keys and update feed addresses come from your environment and are never stored in the
repository.

## Writing style

Use the same style in the app and the docs.

- Sentence case and plain verbs: "Open terminal", not "Open Terminal" or "Launch the terminal experience".
- No em dashes. Use a comma, a colon or a new sentence.
- Say what a thing does, in words a person would say out loud. Skip marketing words.
  `scripts/public/leakscan.py` flags the common ones in Markdown.
- Write for a reader who has never seen Switchboard. Name a thing by what it is the first time a page uses it.
- A feature that is off or not set up says so and links to where to set it up.
- `docs/diagrams/README.md` is the full style guide for the docs.

## Keep personal details out of Git

Never commit host names, IP addresses, user names or home folder paths from your own setup. Use `192.0.2.x`
addresses, `example.com` and `/Users/you` in examples and tests. The leak scan in CI catches the usual cases, and
`--deny <file>` adds your own private terms from a file kept outside the repo.

## Commits and pull requests

- Keep each commit to one change, with a message that says what changed and why.
- Note any judgment call as one dated line in `docs/decisions.md`.
- When you change how the pieces fit together, update `docs/architecture.md` in the same change.
- By sending a pull request you agree that your change is released under the GNU AGPL-3.0, the same license as
  the rest of the project.
