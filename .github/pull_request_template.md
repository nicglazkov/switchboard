## What this changes

## Platform support

<!-- For a feature change, update docs/platforms.md. Describe changes and gaps on Mac, Windows, Linux, iPhone and Android. List devices tried. Otherwise say why support stays the same. -->

## Cleanup and resource use

<!-- For new files, packages or background programs, say when they go away. Explain any increase beyond the resource limits. -->

## How you tested it

- [ ] `python3 -m unittest discover -s tests -t .`
- [ ] `cargo test`, `cargo fmt --check` and `cargo clippy` in `native/`
- [ ] `python3 scripts/public/leakscan.py .` is clean
- [ ] Judgment calls are in `docs/decisions.md`
