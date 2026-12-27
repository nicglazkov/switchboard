"""Check the exact release and independent review evidence before publishing."""
import argparse
import hashlib
import json
import re
from pathlib import Path

import artifact_paths


def digest(path):
    h = hashlib.sha256()
    with path.open('rb') as f:
        for block in iter(lambda: f.read(1024 * 1024), b''):
            h.update(block)
    return h.hexdigest()


def inventory(out, review, commit):
    if not re.fullmatch('[a-f0-9]{40}', commit):
        raise ValueError('Use the full commit ID.')
    if not out.is_dir() or out.is_symlink() or review.is_symlink():
        raise ValueError('Check the release and review folders.')
    files = sorted(out.iterdir())
    if not files:
        raise ValueError('No finished downloads to review.')
    result = {'commit': commit, 'downloads': {}}
    for path in files:
        if path.is_symlink() or not path.is_file():
            raise ValueError('Expected finished files only.')
        result['downloads'][path.name] = digest(path)
    for group in ('pictures', 'installer', 'issues', 'jobs'):
        folder = review / group
        if folder.is_symlink() or not folder.is_dir():
            raise ValueError('Missing review folder for ' + group)
        result[group] = {}
        for path in sorted(folder.iterdir()):
            if path.is_symlink() or not path.is_file() or not path.stat().st_size:
                raise ValueError('Use nonempty regular files for ' + group)
            if (artifact_paths.home_paths(path.name.encode()) or artifact_paths.commit_ids(path.name.encode(), commit)
                    or artifact_paths.scan(path) or artifact_paths.scan(path, commit)):
                raise ValueError('Private or unreadable material in ' + group)
            result[group][path.name] = digest(path)
        if not result[group]:
            raise ValueError('No evidence for ' + group)
    return result


def verify(out, review, commit, prepare=False):
    current = inventory(out, review, commit)
    if prepare:
        return json.dumps(dict(current, passed=False), indent=2)
    receipt = review / 'review.json'
    if receipt.is_symlink() or not receipt.is_file():
        raise ValueError('The independent review is missing.')
    saved = json.loads(receipt.read_text(encoding='utf-8'))
    if not isinstance(saved, dict) or saved.pop('passed', None) is not True or saved != current:
        raise ValueError('The review failed or the files changed. Review them again.')
    return 'Independent review matches the release.'


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('out', type=Path)
    parser.add_argument('review', type=Path)
    parser.add_argument('commit')
    parser.add_argument('--prepare', action='store_true')
    args = parser.parse_args()
    try:
        print(verify(args.out, args.review, args.commit, args.prepare))
    except ValueError as e:
        parser.error(str(e))
    except OSError:
        parser.error('Cannot read the release review.')
