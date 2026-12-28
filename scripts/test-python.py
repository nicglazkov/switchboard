#!/usr/bin/env python3
"""Run every Python test file in a process of its own, several at a time.

    python3 scripts/test-python.py [-j 4] [--timeout 1200] [tests.test_x ...]

A file that hangs is stopped after the time limit and named, and the others still finish.
"""
import argparse, glob, os, re, subprocess, sys, time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
# Tests never reach a server or hub that runs on this computer.
AWAY = {'SWITCHBOARD_HUB_URL': 'http://127.0.0.1:1', 'SWITCHBOARD_URL': 'http://127.0.0.1:1'}


def run(name, limit):
    began = time.monotonic()
    try:
        r = subprocess.run([sys.executable, '-X', 'faulthandler', '-m', 'unittest', name], cwd=str(ROOT), env=dict(os.environ, **AWAY),
                           stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=limit)
        code, out = r.returncode, r.stdout
    except subprocess.TimeoutExpired as e:
        code, out = 124, (e.stdout or b'') + f'\nStopped after {limit} s.'.encode()
    return name, code, out.decode('utf-8', 'replace'), time.monotonic() - began


def skipped_on_load(code, out):
    """A module can raise SkipTest before unittest creates a result."""
    return (code == 1 and not re.search(r'^Ran \d+ test', out, re.M)
            and 'Traceback (most recent call last):' in out
            and re.search(r'\nunittest\.case\.SkipTest(?:: [^\n]*)?\s*\Z', out) is not None)


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument('-j', type=int, default=min(4, os.cpu_count() or 1), help='files at a time')
    ap.add_argument('--timeout', type=int, default=1200, help='seconds for one file')
    ap.add_argument('names', nargs='*')
    a = ap.parse_args()
    names = a.names or sorted(str(Path(p).relative_to(ROOT).with_suffix('')).replace(os.sep, '.')
                              for p in glob.glob(str(ROOT / 'tests' / '**' / 'test*.py'), recursive=True))
    ran = skipped = 0
    bad, took = [], []
    began = time.monotonic()
    with ThreadPoolExecutor(max(1, a.j)) as pool:
        for name, code, out, secs in pool.map(lambda n: run(n, a.timeout), names):
            took.append((secs, name))
            m = re.search(r'Ran (\d+) test', out)
            ran += int(m[1]) if m else 0
            m = re.search(r'skipped=(\d+)', out)
            skipped += int(m[1]) if m else 0
            if skipped_on_load(code, out):
                skipped += 1
            elif code and not (code == 5 and 'Ran 0 tests' in out):
                bad.append(name)
                print(f'=== {name} failed ({code})\n{out[-6000:]}', flush=True)
    print('slowest: ' + ', '.join(f'{n} {s:.0f} s' for s, n in sorted(took, reverse=True)[:5]))
    print(f'{ran} tests in {len(names)} files, {skipped} skipped, {time.monotonic() - began:.0f} s. '
          + (f'Failed: {", ".join(bad)}' if bad else 'All passed.'))
    return bool(bad)


if __name__ == '__main__':
    sys.exit(main())
