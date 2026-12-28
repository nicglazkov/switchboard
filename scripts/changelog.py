#!/usr/bin/env python3
"""Write CHANGELOG.md from the app's own release notes (RELEASES in native/crates/sb-desktop/src/about.rs, the list
About > What's new shows), so the two never disagree. Each version's notes are grouped under Added, Changed, Fixed
and Removed. Each version is dated by the first commit that set it in native/Cargo.toml; a version not committed
yet is dated today.

    scripts/changelog.py            # rewrite CHANGELOG.md
    scripts/changelog.py --check    # exit 1 when CHANGELOG.md is out of date or the notes break a rule
"""
from pathlib import Path
import datetime, json, os, re, subprocess, sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
ABOUT = os.path.join(ROOT, 'native/crates/sb-desktop/src/about.rs')
OUT = os.path.join(ROOT, 'CHANGELOG.md')
REPO = 'https://github.com/nicglazkov/switchboard'
GROUPS = ['Added', 'Changed', 'Fixed', 'Removed']
MAX_WORDS = 35

TOKEN = re.compile(r'"(?:[^"\\]|\\.)*"|\b(?:%s)\(' % '|'.join(GROUPS))


def releases(path=None):
    """[(version, [(group, [note, ...]), ...])], newest first, read from the Rust source."""
    s = Path(path or ABOUT).read_text(encoding='utf-8')
    body = s[s.index('pub const RELEASES'):]
    body = body[:body.index('\n];')]
    out = []
    for tok in TOKEN.findall(body):
        if tok.endswith('('):
            out[-1][1].append((tok[:-1], []))
            continue
        text = json.loads(tok)
        if re.fullmatch(r'\d+\.\d+\.\d+', text):
            out.append((text, []))
        else:
            out[-1][1][-1][1].append(text)
    return out


def problems(rel):
    """What is wrong with the notes, as lines to print: groups out of order, empty, or a note that is too long."""
    bad = []
    for ver, groups in rel:
        names = [g for g, _ in groups]
        if not names or names != [g for g in GROUPS if g in names]:
            bad.append(f'{ver}: groups must be {", ".join(GROUPS)}, each once, in that order (found {names})')
        for g, notes in groups:
            if not notes:
                bad.append(f'{ver}: {g} is empty')
            for n in notes:
                if len(n.split()) > MAX_WORDS:
                    bad.append(f'{ver}: over {MAX_WORDS} words: {n}')
    return bad


def dates():
    """{version: 'YYYY-MM-DD'} from the first commit that put each version in native/Cargo.toml."""
    log = subprocess.run(['git', 'log', '--reverse', '--format=DATE %ad', '--date=short', '-p', '--', 'native/Cargo.toml'],
                         cwd=ROOT, capture_output=True, text=True, check=True).stdout
    seen, day = {}, None
    for line in log.splitlines():
        if line.startswith('DATE '):
            day = line[5:]
        else:
            m = re.match(r'\+version = "(\d+\.\d+\.\d+)"', line)
            if m and m.group(1) not in seen:
                seen[m.group(1)] = day
    return seen


def noted(ver):
    """The day the release notes first named `ver`, for a version that never sat in Cargo.toml on its own."""
    out = subprocess.run(['git', 'log', '--reverse', '--format=%ad', '--date=short', '-S', f'"{ver}"', '--',
                          'native/crates/sb-desktop/src/about.rs'], cwd=ROOT, capture_output=True, text=True).stdout.split()
    return out[0] if out else None


def render(rel=None, d=None):
    rel = releases() if rel is None else rel
    if d is None:
        d, today = dates(), datetime.date.today().isoformat()
        for ver, _ in rel:
            d.setdefault(ver, noted(ver) or today)
    lines = ['# Changelog', '',
             'Every user-visible change in each version of Switchboard, newest first. The app shows the same notes in',
             f'About > What\'s new. Downloads are on the [releases page]({REPO}/releases).', '']
    for ver, groups in rel:
        lines += [f'## {ver} ({d[ver]})', '']
        for g, notes in groups:
            lines += [f'### {g}', '']
            lines += [f'- {n}' for n in notes]
            lines.append('')
    return '\n'.join(lines)


if __name__ == '__main__':
    bad = problems(releases())
    for line in bad:
        print(line, file=sys.stderr)
    text = render()
    if '--check' in sys.argv:
        cur = Path(OUT).read_text(encoding='utf-8') if os.path.exists(OUT) else ''
        if cur != text:
            print('CHANGELOG.md is out of date: run scripts/changelog.py', file=sys.stderr)
        sys.exit(0 if cur == text and not bad else 1)
    if bad:
        sys.exit(1)
    Path(OUT).write_text(text, encoding='utf-8')
    print(f'wrote {OUT} ({len(releases())} versions, {sum(len(n) for _, gs in releases() for _, n in gs)} notes)')
