#!/usr/bin/env python3
"""Look for things that must not be published: personal names, home paths, private addresses,
secrets, em dashes, and stock filler phrases in prose.

    leakscan.py [--deny FILE] [--history] [--strict] [--known FILE] PATH...
    leakscan.py --history --write-known FILE PATH     list what is in the history now as known

PATH is a folder or a file. The names of files and folders are checked like what is in them. With
--history, PATH must be a git checkout and every commit message, author, committer, file name and
blob in its history is checked too.

What isn't checked is listed: build folders (SKIP_DIRS) and files over 20 MB. With --strict no folder
but .git is passed over, and anything that still wasn't checked counts as a problem. export.py uses that.

--deny FILE adds your own patterns, one regular expression per line (case-insensitive,
# starts a comment). Keep that file outside the repository: it is the list of what is private
to you. SWITCHBOARD_DENYLIST names a default one.

--known FILE lists what is in the history already and stays there, since a published history is not rewritten: the
place and the kind of each one, never what it is. Those are counted and don't fail the scan, so a new one stands out.
Only history can be known; a file as it is now is always checked. The default is known-history.txt next to this
script, when there is one.

A line that contains "leakscan: allow" is skipped. Exit status is 1 when anything is found, or with --strict when anything was skipped.
"""

import argparse
import hashlib
import json
import os
import re
import subprocess
import sys
import tempfile
from concurrent.futures import ProcessPoolExecutor
from itertools import repeat
from pathlib import Path

TEXT_LIMIT = 20 * 1024 * 1024
SKIP_DIRS = {'.git', 'target', 'node_modules', '__pycache__', '.pytest_cache', 'dist', 'build', '.gradle'}

# Addresses and names that are fine to publish.
PLACEHOLDER_USERS = {'you', 'yourname', 'shared', 'public', 'runner', 'example'}
# Not folders: the paths of the helper's own API for the home computer (sb-node control.rs, own.rs).
HOME_ROUTES = {'status', 'stay', 'stay-checked', 'checked', 'move', 'backup', 'restore', 'receive', 'commit', 'discard', 'holds', 'left'}
OK_EMAIL_DOMAINS = ('example.com', 'example.org', 'example.net', 'users.noreply.github.com',
                    'anthropic.com', 'example', '.local', '.lan', '.internal', '.ts.net')
# GitHub's own addresses: it commits pull request merge refs and web-UI merges, and Dependabot's update messages name
# its support address, so both show up in history.
OK_EMAILS = {'noreply@github.com', 'support@github.com'}
OK_TAILNETS = {'example', 'tail0000', 'tail1234', 'your-tailnet'}
FILE_SUFFIXES = ('.png', '.jpg', '.jpeg', '.svg', '.gif', '.webp', '.ico', '.icns', '.pdf')

RULES = [
    ('em dash', re.compile('\\u2014')),
    ('private address', re.compile(
        r'(?<![\d.])(10\.\d{1,3}\.\d{1,3}\.\d{1,3}|172\.(1[6-9]|2\d|3[01])\.\d{1,3}\.\d{1,3}'
        r'|192\.168\.\d{1,3}\.\d{1,3}|100\.(6[4-9]|[7-9]\d|1[01]\d|12[0-7])\.\d{1,3}\.\d{1,3})(?![\d])')),
    ('home folder', re.compile(r'(/Users/|/home/|[A-Za-z]:\\\\?Users\\\\?)([A-Za-z0-9._-]+)')),
    ('email address', re.compile(r'\b[A-Za-z0-9._%+-]+@([A-Za-z0-9-]+\.)+[A-Za-z]{2,}\b')),
    ('tailnet name', re.compile(r'\b([a-z0-9-]+)\.ts\.net\b')),
    ('private key', re.compile(r'-----BEGIN [A-Z ]*PRIVATE KEY-----')),
    ('api key', re.compile(r'\b(sk-ant-[A-Za-z0-9_-]{16,}|gh[pousr]_[A-Za-z0-9]{30,}|github_pat_[A-Za-z0-9_]{20,}'
                           r'|AKIA[0-9A-Z]{16}|xox[abpr]-[A-Za-z0-9-]{10,}|AIza[0-9A-Za-z_-]{30,})')),
    ('signing identity', re.compile(r'(Developer ID (Application|Installer): [^"\n]*\([A-Z0-9]{10}\)'
                                    r'|DEVELOPMENT_TEAM\s*[=:]\s*"?[A-Z0-9]{10}\b|AuthKey_[A-Z0-9]{10}\.p8)')),
]

# Filler that reads as machine-written. Checked in prose only: Markdown, templates, commit messages.
PROSE = re.compile(r'\b(seamless(ly)?|robust|leverag(e|es|ing)|empower(s|ing)?|delv(e|es|ing)|unlock(s|ing)?'
                   r'|effortless(ly)?|cutting[- ]edge|streamlin(e|es|ed|ing)|elevat(e|es|ing)|supercharg(e|ed|es)'
                   r'|game[- ]chang(er|ing)|next[- ]level|world[- ]class|revolutioni[sz](e|es|ing)|tapestry'
                   r'|a testament to|in today\'s|whether you\'re|it\'s worth noting|dive (in|into)|embark'
                   r'|holistic|synerg(y|ies)|unleash(es|ing)?|boasts?|nestled|bustling|meticulous(ly)?)\b', re.I)
PROSE_SUFFIXES = ('.md', '.yml', '.yaml', '.txt')

# Other projects' license texts, copied word for word: their authors' names, emails and punctuation are theirs to keep.
# Addresses, home folders and keys are still checked in them.
THIRD_PARTY = {'THIRD-PARTY-NOTICES.txt'}
THIRD_PARTY_SKIP = {'email address', 'em dash'}


def allowed(rule, m):
    s = m.group(0)
    if rule == 'private address':
        # Stand-ins that tests use for "some LAN", "some tailnet address" and the Android emulator's host.
        return s.startswith(('10.0.0.', '100.64.0.')) or s == '10.0.2.2'
    if rule == 'home folder':
        if m.group(1) == '/home/' and m.group(2) in HOME_ROUTES:
            return True
        return m.group(2).lower() in PLACEHOLDER_USERS or m.group(2).startswith(('$', '%', '<'))
    if rule == 'email address':
        d = s.split('@', 1)[1].lower()
        return (s.lower() in OK_EMAILS or d.endswith(OK_EMAIL_DOMAINS) or d.endswith(FILE_SUFFIXES)
                or s.lower().startswith('git@'))
    if rule == 'tailnet name':
        return m.group(1) in OK_TAILNETS
    return False


def load_deny(path):
    out = []
    if not path:
        return out
    with open(os.path.expanduser(path), encoding='utf-8') as f:
        for line in f:
            line = line.strip()
            if line and not line.startswith('#'):
                out.append(re.compile(line, re.I))
    return out


def check_text(where, text, deny, prose, found, binary=False, third_party=False):
    if third_party:
        deny, prose = [], False
    above = ''
    for n, line in enumerate(text.splitlines(), 1):
        # ("allow next line" on the line above, for a line a formatter will not leave a comment on)
        skip, above = 'leakscan: allow' in line or 'leakscan: allow next line' in above, line
        if skip:
            continue
        for rule, rx in RULES:
            if (binary or third_party) and rule in THIRD_PARTY_SKIP:
                continue
            for m in rx.finditer(line):
                if not allowed(rule, m):
                    found.append(f'{where}:{n}: {rule}: {m.group(0)!r}')
        for rx in deny:
            for m in rx.finditer(line):
                found.append(f'{where}:{n}: private term: {m.group(0)!r}')
        if prose:
            for m in PROSE.finditer(line):
                found.append(f'{where}:{n}: filler word: {m.group(0)!r}')


def decode(data):
    if b'\0' in data[:8192]:
        # A binary file: check the printable runs in it, so a path baked into a build is still caught.
        return '\n'.join(s.decode('ascii') for s in re.findall(rb'[\x20-\x7e]{6,}', data)), False
    return data.decode('utf-8', 'replace'), True


def check_name(where, name, deny, found):
    """The same rules for a file's path. The private terms are looked for in third-party files' names too."""
    for rule, rx in RULES:
        # (a folder called home somewhere inside docs/ is not a home folder)
        for m in rx.finditer(name):
            if rule == 'home folder' and m.start() > 0 and m.group(1) == '/home/':
                continue
            if not allowed(rule, m):
                found.append(f'{where}: name: {rule}: {m.group(0)!r}')
    for rx in deny:
        for m in rx.finditer(name):
            found.append(f'{where}: name: private term: {m.group(0)!r}')


def too_big(size):
    return f'{size / 1048576:.0f} MB, over the {TEXT_LIMIT // 1048576} MB this reads'


def scan_file(path, shown, deny, found, skipped):
    if os.path.getsize(path) > TEXT_LIMIT:
        skipped.append(f'{shown}: {too_big(os.path.getsize(path))}')
        return
    with open(path, 'rb') as f:
        text, is_text = decode(f.read())
    check_text(shown, text, deny, is_text and shown.endswith(PROSE_SUFFIXES), found, not is_text,
               os.path.basename(shown) in THIRD_PARTY)


def scan_tree(root, deny, found, skipped, strict=False):
    if os.path.isfile(root):
        # (a path under this folder is what gets published; where it is on this computer is not)
        rel = os.path.relpath(root)
        check_name(root, os.path.basename(root) if rel.startswith('..') else rel, deny, found)
        scan_file(root, root, deny, found, skipped)
        return

    def failed(e):
        raise e

    for d, dirs, files in os.walk(root, onerror=failed):
        dirs[:], files = [x for x in dirs if x != '.git'], [x for x in files if x != '.git']  # (a file in a worktree)
        for name in sorted(dirs + files):
            p = os.path.join(d, name)
            shown = os.path.relpath(p, root)
            check_name(shown, shown if name in files or os.path.islink(p) else name, deny, found)
            if os.path.islink(p):  # what it points to is published as text
                check_text(shown + ' (link)', os.readlink(p), deny, False, found)
            elif name in files:
                scan_file(p, shown, deny, found, skipped)
            elif name in SKIP_DIRS and not strict:
                skipped.append(f'{shown}/: a build or cache folder')
        dirs[:] = sorted(x for x in dirs if strict or x not in SKIP_DIRS)


def git(root, *args):
    return subprocess.run(['git', '-C', root, *args], check=True, capture_output=True).stdout


def fingerprint(value):
    return hashlib.sha256(json.dumps(value, sort_keys=True).encode()).hexdigest()


def history_rules(deny, known, deny_file=None):
    # Include the exact scanner, regex inputs and interpreter. No private patterns on disk.
    return fingerprint([hashlib.sha256(Path(__file__).read_bytes()).hexdigest(), sys.version,
                        [(name, r.pattern, r.flags) for name, r in RULES],
                        [(r.pattern, r.flags) for r in deny], sorted(known),
                        hashlib.sha256(Path(deny_file).expanduser().read_bytes()).hexdigest() if deny_file else None])


def remembered(path, rules):
    if path:
        try:
            data = json.loads(Path(path).read_text(encoding='ascii'))
            entries = data['clean']
            if (data['rules'] == rules and isinstance(entries, list)
                    and data['checksum'] == fingerprint([rules, entries])):
                return set(entries)
        except (OSError, ValueError, TypeError, KeyError, RecursionError):
            pass
    return set()


def remember(path, rules, clean):
    if not path:
        return
    tmp = None
    try:
        path = Path(path)
        path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
        entries = sorted(clean)
        with tempfile.NamedTemporaryFile(mode='w', dir=path.parent, delete=False) as f:
            tmp = f.name
            json.dump(dict(rules=rules, clean=entries, checksum=fingerprint([rules, entries])), f)
        os.replace(tmp, path)
    except OSError:
        print('leakscan: could not save history cache', file=sys.stderr)
        if tmp:
            try:
                os.unlink(tmp)
            except OSError:
                pass


def objects(root, shas):
    """Kind, size and bytes of each object, all from one git. Two gits for each file made a long history take over ten minutes."""
    if not shas:
        return
    with subprocess.Popen(['git', '-C', root, 'cat-file', '--batch'], stdin=subprocess.PIPE, stdout=subprocess.PIPE) as p:
        for sha in shas:  # one at a time, so neither side can fill a pipe while the other waits
            p.stdin.write(sha.encode() + b'\n')
            p.stdin.flush()
            head = p.stdout.readline().split()
            if len(head) != 3 or head[0] != sha.encode():
                raise ValueError(f'git could not read {sha}')
            data = p.stdout.read(int(head[2]))
            if len(data) != int(head[2]) or p.stdout.read(1) != b'\n':
                raise ValueError(f'git stopped while reading {sha}')
            yield head[1], int(head[2]), data
        p.stdin.close()
    if p.returncode:
        raise ValueError('git could not read the history')


def scan_objects(root, todo, deny):
    """The clean, found and skipped of these objects. A failure ends the whole scan."""
    clean, found, skipped = [], [], []
    for (key, sha, path), (kind, size, data) in zip(todo, objects(root, [sha for _, sha, _ in todo])):
        if kind != b'blob':
            clean.append(key)
            continue
        if size > TEXT_LIMIT:
            skipped.append(f'history {sha[:10]} {path}: {too_big(size)}')
            continue
        text, is_text = decode(data)
        before = len(found)
        check_text(f'history {sha[:10]} {path}', text, deny, is_text and path.endswith(PROSE_SUFFIXES), found,
                   not is_text, os.path.basename(path) in THIRD_PARTY)
        if len(found) == before:
            clean.append(key)
    return clean, found, skipped


def scan_history(root, deny, found, skipped, cache=None, rules=None):
    # Enumerate all refs every time, including after a force push. Retain only clean
    # entries still reachable. Findings (even known ones) and skips are always replayed.
    if cache and rules is None:
        rules = history_rules(deny, set())
    previous = remembered(cache, rules)
    clean = set()
    log = git(root, 'log', '--all', '-z', '--format=%H%x00%an <%ae>%x00%cn <%ce>%x00%B')
    fields = log.decode('utf-8', 'replace').split('\x00')
    if fields.pop() or len(fields) % 4:
        raise ValueError('Incomplete commit log')
    for i in range(0, len(fields), 4):
        entry = fields[i:i + 4]
        sha, author, committer, body = entry
        key = 'commit:' + sha + ':' + fingerprint(entry)
        if key in previous:
            clean.add(key)
            continue
        before = len(found)
        check_text(f'commit {sha[:10]} author', author + '\n' + committer, deny, False, found)
        check_text(f'commit {sha[:10]} message', body, deny, True, found)
        if len(found) == before:
            clean.add(key)
    # Every name a file ever had. (rev-list below gives one name for each content, not all of them.)
    names = git(root, 'log', '--all', '--root', '-m', '--no-renames', '--name-only', '-z', '--format=')
    for name in sorted({n.strip('\n') for n in names.decode('utf-8', 'replace').split('\0')} - {''}):
        check_name(f'history {name}', name, deny, found)
    blobs = git(root, 'rev-list', '--all', '--objects').decode().split('\n')
    seen, todo = set(), []
    for line in blobs:
        if ' ' not in line:
            continue
        sha, path = line.split(' ', 1)
        if sha in seen:
            continue
        seen.add(sha)
        # The same bytes under another name may have different prose/vendor rules.
        key = 'object:' + sha + ':' + fingerprint(path)
        if key in previous:
            clean.add(key)
            continue
        todo.append((key, sha, path))
    if len(todo) > 500:  # the patterns take ten minutes on one core for the whole history
        n = min(8, os.cpu_count() or 1)
        parts = [todo[i:i + 100] for i in range(0, len(todo), 100)]
        with ProcessPoolExecutor(n) as pool:
            results = list(pool.map(scan_objects, repeat(root), parts, repeat(deny)))
    else:
        results = [scan_objects(root, todo, deny)]
    for more_clean, more_found, more_skipped in results:  # (map keeps the order)
        clean.update(more_clean)
        found.extend(more_found)
        skipped.extend(more_skipped)
    remember(cache, rules, clean)


def place(line):
    """Where a finding is and its kind, without what was found. In the history that names it for good: a commit or a
    blob never changes. None for a file as it is now, which can't be known."""
    m = re.match(r'(?:commit|history) .*?:\d+: [^:]+(?=: )', line)
    return m and m[0]


def load_known(path):
    if not os.path.isfile(path):
        return set()
    with open(path, encoding='utf-8') as f:
        return {line.rstrip('\n') for line in f if line.strip() and not line.startswith('#')}


def main():
    ap = argparse.ArgumentParser(description=__doc__.split('\n')[0])
    ap.add_argument('paths', nargs='+')
    ap.add_argument('--deny', default=os.environ.get('SWITCHBOARD_DENYLIST'))
    ap.add_argument('--secrets-only', action='store_true', help='Report only secret counts in private CI.')
    ap.add_argument('--history-cache', help='private history cache outside the checkout')
    ap.add_argument('--history', action='store_true')
    ap.add_argument('--known', default=os.path.join(os.path.dirname(os.path.abspath(__file__)), 'known-history.txt'))
    ap.add_argument('--write-known', metavar='FILE')
    ap.add_argument('--strict', action='store_true')
    a = ap.parse_args()
    deny = load_deny(a.deny)
    found, skipped = [], []
    for p in a.paths:
        scan_tree(p, deny, found, skipped, a.strict)
        if a.history:
            rules = history_rules(deny, load_known(a.known), a.deny) if a.history_cache else None
            scan_history(p, deny, found, skipped, a.history_cache, rules)
    if a.secrets_only:
        count = sum(any(': ' + rule + ': ' in line for rule in ('private key', 'api key')) for line in found)
        print(f'leakscan: {count} possible secrets and {len(skipped)} skipped files', file=sys.stderr)
        return int(bool(count or (a.strict and skipped)))
    if a.write_known:
        known = sorted({place(line) for line in found} - {None})
        with open(a.write_known, 'w', encoding='utf-8') as f:
            f.write('# Private details that are in the published history already, which the owner decided to leave there.\n'
                    '# leakscan.py --write-known makes this list. It says where each one is and never what it is.\n')
            f.writelines(k + '\n' for k in known)
        print(f'leakscan: listed {len(known)} place(s) as known in {a.write_known}', file=sys.stderr)
        return 0
    known = load_known(a.known)
    new = [line for line in found if place(line) not in known]
    if len(new) < len(found):
        print(f'leakscan: {len(found) - len(new)} in the history are listed as known', file=sys.stderr)
    found = new
    for line in found:
        print(line)
    for line in skipped:
        print(f'not checked: {line}')
    if found:
        print(f'leakscan: {len(found)} problem(s)', file=sys.stderr)
        return 1
    if skipped and a.strict:
        print(f'leakscan: {len(skipped)} not checked', file=sys.stderr)
        return 1
    print('leakscan: clean' + (f', but {len(skipped)} not checked (listed above)' if skipped else ''), file=sys.stderr)
    return 0


if __name__ == '__main__':
    sys.exit(main())
