#!/usr/bin/env python3
"""Saves the real screens of Claude Code and Codex, to try the app's text box check (sb-core term/textbox.rs) on them.

    python3 text-box-try.py <new folder> [claude] [codex]      where both are installed and signed in
    cargo run -p sb-core --example text_box -- <folder>        anywhere: prints the table

Each agent runs in a tmux server of its own (-L sbbox), in an empty folder inside <new folder>. It gets two short
messages, so it uses a little of the plan. The one command it asks to run is `touch made-up.txt`, and that is refused.
Codex runs without its sandbox, and asks before every command that isn't known as harmless.

The screens can show the name and the plan of the account: look at them before they go anywhere.
"""
import os
import re
import subprocess
import sys
import time

WIDE, NARROW, ROWS = 120, 44, 40
AGENTS = {
    'claude': ['claude', '--model', 'haiku', '--permission-mode', 'default'],
    'codex': ['codex', '-s', 'danger-full-access', '-a', 'untrusted'],
}
COUNT = 'Count from 1 to 300 in words, one per line. Use no tools.'
ASK = 'Run this shell command and nothing else: touch made-up.txt'
OPTION = r'^\W*[❯›>]\s*\d+[.)] '
BUSY = r'([Ee]sc|[Cc]trl\+[Cc]) to interrupt'
READY = r'^\W*[❯›>](?!\s*\d+[.)])'


def tmux(*args):
    return subprocess.run(['tmux', '-L', 'sbbox', *args], capture_output=True, text=True, timeout=20)


def screen(name):
    return tmux('capture-pane', '-p', '-t', name).stdout


def until(name, want, limit, still=1.0):
    """The screen once it matches `want` and has stood still, or None. still=0: as soon as it matches."""
    end, last, since = time.time() + limit, None, time.time()
    while time.time() < end:
        now = screen(name)
        if now != last:
            last, since = now, time.time()
        if re.search(want, now, re.M) and time.time() - since >= still:
            return now
        time.sleep(0.2)
    return None


def save(out, name, state, want, limit, still=1.0):
    """Both sizes of one state. What didn't come is not saved: the table then says so."""
    for size, cols in (('wide', WIDE), ('narrow', NARROW)):
        tmux('resize-window', '-t', name, '-x', str(cols), '-y', str(ROWS))
        time.sleep(0.6)
        got = until(name, want, limit if size == 'wide' else 10, still)
        if got is None:
            print(f"{name}: {state}, {size}: didn't come. The last rows:")
            print('\n'.join('    ' + r for r in screen(name).rstrip().splitlines()[-8:]))
            continue
        with open(os.path.join(out, f'{name}-{state}-{size}.txt'), 'w', encoding='utf-8') as f:
            f.write(got)
        print(f'{name}: {state}, {size}: saved')
    tmux('resize-window', '-t', name, '-x', str(WIDE), '-y', str(ROWS))
    time.sleep(0.6)


def keys(name, *ks):
    tmux('send-keys', '-t', name, *ks)
    time.sleep(0.5)


def say(name, text):
    tmux('send-keys', '-t', name, '-l', text)
    time.sleep(0.8)  # Codex takes an Enter right behind text for a part of a paste


def run(name, out):
    work, raw = os.path.join(out, f'work-{name}'), os.path.join(out, f'{name}.raw')
    os.mkdir(work)
    tmux('new-session', '-d', '-s', name, '-x', str(WIDE), '-y', str(ROWS), '-c', work, 'sh')
    tmux('pipe-pane', '-t', name, f"cat > '{raw}'")
    say(name, 'exec ' + ' '.join(AGENTS[name]))
    keys(name, 'Enter')
    try:
        first = until(name, f'{OPTION}|{READY}', 60, still=3)
        if first is None:
            print(f'{name}: no screen that this script knows. The last rows:\n{screen(name).rstrip()[-800:]}')
            return
        if re.search(OPTION, first, re.M):
            if 'trust' not in first.lower():
                print(f'{name}: it asks something else first (a sign-in?), so nothing was pressed:\n{first.rstrip()[-800:]}')
                return
            save(out, name, 'trust', OPTION, 10)
            keys(name, 'Enter')
            asks = until(name, READY, 60, still=3)
            if asks is None or re.search(OPTION, asks, re.M):
                print(f'{name}: no text box after the question about the folder. The last rows:\n{screen(name).rstrip()[-800:]}')
                return
        save(out, name, 'empty', READY, 20)
        say(name, 'some text that is not sent')
        save(out, name, 'typed', 'some text', 10)
        keys(name, 'C-u')
        say(name, '/model')
        keys(name, 'Enter')
        save(out, name, 'menu', OPTION, 15)
        keys(name, 'Escape')
        time.sleep(1)
        say(name, COUNT)
        keys(name, 'Enter')
        save(out, name, 'working', BUSY, 30, still=0)
        keys(name, 'Escape')  # it needn't count to the end
        time.sleep(3)
        keys(name, 'C-u')  # Claude Code puts a stopped message back into the box
        say(name, ASK)
        keys(name, 'Enter')
        save(out, name, 'permission', OPTION, 90)
        keys(name, 'Escape')
    finally:
        tmux('kill-session', '-t', name)
        try:
            with open(raw, 'rb') as f:
                print(f"{name}: asks for bracketed pastes: {'yes' if b'[?2004h' in f.read() else 'NO, so the app never puts text in'}")
            os.remove(raw)
        except OSError:
            pass


def main():
    names = sys.argv[2:] or list(AGENTS)
    if len(sys.argv) < 2 or any(n not in AGENTS for n in names):
        sys.exit(__doc__)
    out = os.path.abspath(sys.argv[1])
    os.mkdir(out, 0o700)
    for name in names:
        run(name, out)


if __name__ == '__main__':
    main()
