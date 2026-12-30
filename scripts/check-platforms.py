#!/usr/bin/env python3
"""Check local feature changes, including both sides of moves, without contacting a remote."""
import argparse
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
TABLE = 'docs/platforms.md'
AREAS = ('agent/', 'server/', 'native/crates/', 'ios/App/', 'ios/Shared/', 'ios/Widget/',
         'ios/Notifications/', 'android-native/app/src/main/', 'android-native/core/src/main/',
         'scripts/install/', 'docs/features/')
FEATURES = {'docs/FEATURES.md', 'ios/project.yml'}


def git(*args):
    return subprocess.check_output(['git', *args], cwd=ROOT)


def changed(base):
    commit = git('rev-parse', '--verify', '--end-of-options', base + '^{commit}').strip().decode('ascii')
    paths = git('diff', '--name-only', '--no-renames', '-z', commit, '--')
    paths += git('ls-files', '--others', '--exclude-standard', '-z')
    names = set(paths.decode('utf-8', 'surrogateescape').split('\0')) - {''}
    if TABLE in names:
        diff = git('diff', '--no-ext-diff', '--unified=0', commit, '--', TABLE)
        # Editing only a heading or alignment markers does not document a feature.
        rows = (line[2:].split(b'|', 1)[0].strip() for line in diff.splitlines()
                if line.startswith((b'+|', b'-|')))
        if not any(name != b'Feature' and name.strip(b'-: ') for name in rows):
            names.remove(TABLE)
    return names


def check(paths, reason):
    features = sorted(p for p in paths if p in FEATURES or p.startswith(AREAS))
    if not features:
        return 0
    if TABLE in paths and (ROOT / TABLE).is_file():
        return 0
    if reason.strip():
        print('Platform support unchanged:', reason.strip())
        return 0
    print('Update docs/platforms.md or give --reason for these changes:', *features, sep='\n', file=sys.stderr)
    return 1


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base', default='HEAD', help='Local commit to compare with the working tree.')
    parser.add_argument('--reason', default='', help='Why platform support stays the same.')
    args = parser.parse_args()
    sys.exit(check(changed(args.base), args.reason))
