"""Read-only resource samples. Redirect stdout to a JSONL file. The table goes to stderr.
Use --seconds 3600 --interval 30 for an hour. Use --compare BEFORE AFTER for two saved runs.
CPU percent is per core. Windows reports handles instead of file descriptors.
"""
import argparse
import json
import math
import os
import platform
from pathlib import Path
import re
import stat as mode
import subprocess
import sys
import time

SYSTEM = {'darwin': 'mac', 'win32': 'windows', 'linux': 'linux'}.get(sys.platform)
PARTS = ('desktop', 'server', 'helper', 'launcher', 'node', 'hub', 'downloads', 'tools')
FIELDS = ('processes', 'rss_mib', 'cpu_seconds', 'cpu_pct', 'files', 'threads', 'children', 'disk_mib')


def role(command):
    # Inspect only the executable and script position. A chat mentioning a command is not that process.
    match = re.match(r'^\s*(?:"([^"]+)"|(\S+))\s*(.*)', command, re.S)
    if not match:
        return
    if re.match(r'^/(?:Applications|Users/[^/]+/Applications)/[^\n]*?Switchboard\.app/Contents/MacOS/Switchboard(?:\s|$)', command):
        return 'desktop'
    exe = (match[1] or match[2]).replace('\\', '/').split('/')[-1].lower().removesuffix('.exe')
    if exe in ('switchboard', 'switchboard-desktop'):
        return 'desktop'
    if exe in ('switchboard-node', 'switchboard-hub'):
        return exe.split('-')[1]
    if not re.fullmatch(r'pythonw?[\d.]*|py', exe):
        return
    rest = re.sub(r'^(?:-[BEsSuIO]+\s+)*', '', match[3])
    if rest.startswith('-c '):
        # The helper re-execs from bytecode with a fixed Python prelude.
        _, marker, rest = rest.partition('sys.exit(sb.main(sys.argv))')
        if not marker:
            return
        rest = rest.lstrip('" ')
    script = re.match(r'^(?:-\w+\s+)*(?:"([^"]+)"|(\S+))\s*(.*)', rest, re.S)
    if not script:
        return
    path = (script[1] or script[2]).replace('\\', '/').lower()
    name = path.split('/')[-1]
    if path.endswith('/scripts/lab/fakefleet.py') or path == 'scripts/lab/fakefleet.py':
        return 'server'
    if name == 'sb.py':
        verb = script[3].split(None, 1)[:1]
        if verb == ['launcher']:
            return 'launcher'
        return 'tools' if verb in (['mcp'], ['attach'], ['codex-run'], ['acp-run']) else 'helper'
    if '/switchboard/' in path or path.startswith('switchboard/') or path.endswith('/server/server.py') or path == 'server/server.py':
        return {'server.py': 'server', 'hub.py': 'hub', 'downloads.py': 'downloads',
                'logfile.py': 'tools'}.get(name)


def read(*args):
    return subprocess.check_output(args, stderr=subprocess.DEVNULL, timeout=30).decode(errors='replace')


def cpu_time(value):
    days, _, rest = value.rpartition('-')
    return int(days or 0) * 86400 + sum(float(x) * 60 ** i for i, x in enumerate(reversed(rest.split(':'))))


def processes():
    # pid, parent, part, birth marker, RSS bytes, CPU seconds, open files, threads
    if SYSTEM == 'windows':
        cmd = """$ErrorActionPreference='Stop'
[Console]::OutputEncoding=[Text.Encoding]::UTF8
Get-CimInstance Win32_Process | ForEach-Object {
ConvertTo-Json -Compress -InputObject @($_.ProcessId,$_.ParentProcessId,$_.CommandLine,$_.CreationDate.Ticks,$_.WorkingSetSize,
([double]$_.UserModeTime+[double]$_.KernelModeTime),$_.HandleCount,$_.ThreadCount)
}"""
        for line in read('powershell.exe', '-NoProfile', '-NonInteractive', '-Command', cmd).splitlines():
            pid, parent, args, born, rss, ticks, handles, threads = json.loads(line)
            yield pid, parent, role(args or ''), born, int(rss), ticks / 1e7, handles, threads
    elif SYSTEM == 'linux':
        hz = os.sysconf('SC_CLK_TCK')
        for d in Path('/proc').iterdir():
            if not d.name.isdigit():
                continue
            try:
                stat = d.joinpath('stat').read_bytes().rsplit(b') ', 1)[1].split()
                part = None
                if d.stat().st_uid == os.getuid():
                    with (d / 'cmdline').open('rb') as f:
                        args = f.read(4096).decode(errors='replace').split('\0')
                    part = role(' '.join('"' + a + '"' if ' ' in a else a for a in args))
                files = None
                if part:
                    try:
                        files = len(os.listdir(d / 'fd'))
                    except OSError:
                        pass
                yield (int(d.name), int(stat[1]), part, stat[19], int(stat[21]) * os.sysconf('SC_PAGE_SIZE'),
                       (int(stat[11]) + int(stat[12])) / hz, files, int(stat[17]))
            except (OSError, IndexError, ValueError):
                continue
    else:
        for line in read('ps', '-ww', '-U', str(os.getuid()), '-o', 'pid=,ppid=,rss=,time=,lstart=,command=').splitlines():
            row = line.split(None, 9)
            if len(row) != 10:
                continue
            pid, parent, rss, cpu = row[:4]
            part = role(row[9])
            files = threads = None
            if part:
                try:
                    threads = len(read('ps', '-M', '-p', pid, '-o', 'pid=').splitlines())
                    files = len(re.findall(r'^f\d+', read('/usr/sbin/lsof', '-nP', '-p', pid, '-Ff'), re.M))
                except (OSError, subprocess.SubprocessError):
                    pass
            yield int(pid), int(parent), part, tuple(row[4:9]), int(rss)*1024, cpu_time(cpu), files, threads


def folders():
    home = Path.home()
    desktop = [Path(os.getenv('XDG_CACHE_HOME') or home / '.cache') / 'switchboard',
               Path(os.getenv('XDG_CONFIG_HOME') or home / '.config') / 'Switchboard']
    if SYSTEM == 'mac':
        app = 'com.glazkov.switchboard.desktop'  # leakscan: allow
        desktop = [home / 'Library/Caches' / app, home / 'Library/Application Support' / app]
    if SYSTEM == 'windows':
        desktop = [Path(os.getenv('LOCALAPPDATA') or home / 'AppData/Local') / 'Switchboard/cache',
                   Path(os.getenv('APPDATA') or home / 'AppData/Roaming') / 'Switchboard']
    return {'server': [Path(os.getenv('SWITCHBOARD_STATE_DIR') or home / '.local/share/switchboard')],
            'helper': [Path(os.getenv('SB_HOME') or home / '.claude/switchboard')],
            'node': [Path(os.getenv('SWITCHBOARD_CONFIG_DIR') or home / '.config/switchboard')],
            'desktop': desktop}


def disk(root):
    total = 0
    pending = [root]
    while pending:
        path = pending.pop()
        try:
            info = path.lstat()
            if mode.S_ISLNK(info.st_mode) or getattr(info, 'st_file_attributes', 0) & 1024:
                continue
            if mode.S_ISDIR(info.st_mode):
                with os.scandir(path) as entries:
                    for entry in entries:
                        try:
                            child = entry.stat(follow_symlinks=False)
                        except FileNotFoundError:
                            continue
                        if getattr(child, 'st_file_attributes', 0) & 1024:
                            continue
                        if mode.S_ISDIR(child.st_mode):
                            pending.append(Path(entry.path))
                        elif mode.S_ISREG(child.st_mode):
                            total += child.st_size
            elif mode.S_ISREG(info.st_mode):
                total += info.st_size
        except FileNotFoundError:
            continue
        except OSError:
            return None
    return total


def sample(rows, roots, old, elapsed):
    rows = list(rows)
    current, result = {}, {}
    for part in PARTS:
        own = [r for r in rows if r[2] == part]
        ids = {r[0] for r in own}
        # A retired PID or a reset counter makes the interval incomplete.
        comparable = len(own) == sum(k[2] == part for k in old)
        delta = 0
        for pid, _, _, born, _, cpu, _, _ in own:
            key = pid, born, part
            current[key] = cpu
            if key not in old or cpu < old[key]:
                comparable = False
            else:
                delta += cpu - old[key]
        sizes = [disk(p) for p in roots.get(part, [])]
        result[part] = dict(processes=len(own), rss_mib=round(sum(r[4] for r in own)/2**20, 3),
                            cpu_seconds=round(sum(r[5] for r in own), 4),
                            cpu_pct=round(100*delta/elapsed, 3) if elapsed and comparable else None,
                            files=sum(r[6] for r in own) if all(r[6] is not None for r in own) else None,
                            threads=sum(r[7] for r in own) if all(r[7] is not None for r in own) else None,
                            children=sum(r[1] in ids for r in rows),
                            disk_mib=round(sum(sizes)/2**20, 3) if None not in sizes else None)
    return result, current


def numeric(v):
    return (type(v) is int and 0 <= v <= sys.float_info.max
            or type(v) is float and math.isfinite(v) and v >= 0)


def summary(lines):
    peak, first, last = {}, {}, {}
    system = None
    for line in lines:
        row = json.loads(line)
        if row['system'] not in ('mac', 'linux', 'windows') or system and system != row['system']:
            raise ValueError
        system = row['system']
        for part, values in row['parts'].items():
            if part not in PARTS:
                raise ValueError
            for key in FIELDS:
                v = values[key]
                if v is None:
                    continue
                if not numeric(v):
                    raise ValueError
                k = part, key
                first.setdefault(k, v)
                peak[k] = max(peak.get(k, 0), v)
                last[k] = v
    if not peak:
        raise ValueError
    return first, peak, last


def table(first, peak, last):
    print('part        metric         start       peak        end     change', file=sys.stderr)
    def cell(value):
        return f'{value:10.3f}' if value is not None else '       n/a'

    for k in sorted(peak):
        change = f'{last[k] - first[k]:+10.3f}' if k in last and k in first else '       n/a'
        print(f'{k[0]:11} {k[1]:12} {cell(first.get(k))} {cell(peak[k])} {cell(last.get(k))} {change}',
              file=sys.stderr)


def checkpoints(lines):
    """First sample within 35 seconds after each mark, without filling holes."""
    marks = {'start': 0, 'hour': 3600, 'day3': 259200}
    points = dict.fromkeys(marks)
    previous = -1
    identity = None
    for line in lines:
        row = json.loads(line)
        now = row['seconds']
        label = {k: row[k] for k in ('system', 'arch', 'build', 'workload', 'chats')}
        if identity is not None and label != identity or not numeric(now) or now <= previous:
            raise ValueError
        identity, previous = label, now
        for name, target in marks.items():
            if points[name] is None and target <= now <= target + 35:
                summary([line])
                parts = {}
                for part in PARTS:
                    values = row['parts'].get(part)
                    if values and values['processes']:
                        parts[part] = {key: values[key] for key in FIELDS}
                    else:
                        parts[part] = None
                points[name] = dict(seconds=now, parts=parts)
    if identity is None:
        raise ValueError
    return dict(**identity, checkpoints=points)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--seconds', type=float, default=60)
    parser.add_argument('--interval', type=float, default=10)
    parser.add_argument('--compare', nargs=2, type=Path)
    parser.add_argument('--build', type=int, default=0)
    parser.add_argument('--workload', choices=('idle', 'hidden', 'busy'), default='idle')
    parser.add_argument('--chats', type=int, help='Number of open test chats, supplied by the operator.')
    parser.add_argument('--checkpoints', type=Path, help='Summarize start, one hour and three days from saved samples.')
    args = parser.parse_args()
    if args.checkpoints:
        with args.checkpoints.open(encoding='utf-8-sig') as stream:
            print(json.dumps(checkpoints(stream), indent=2))
        return
    if args.chats is not None and args.chats < 0:
        parser.error('Use a nonnegative number of chats.')
    if args.compare:
        peaks = []
        for path in args.compare:
            with path.open(encoding='utf-8-sig') as f:
                peaks.append(summary(f)[1])
        table(peaks[0], {k: max(p.get(k, 0) for p in peaks) for k in set().union(*peaks)}, peaks[1])
        return
    if not SYSTEM or not numeric(args.seconds) or not numeric(args.interval) or not args.interval:
        parser.error('Choose a supported system, a duration and a positive interval.')
    start = time.monotonic()
    old, prev, first, peak, last = {}, start, {}, {}, {}
    now = start
    arch = platform.machine()
    while True:
        parts, old = sample(processes(), folders(), old, now-prev)
        line = json.dumps(dict(system=SYSTEM, arch=arch, build=args.build, workload=args.workload,
                               chats=args.chats, seconds=round(now-start, 3), parts=parts))
        print(line, flush=True)
        values = summary([line])[1]
        for k, v in values.items():
            first.setdefault(k, v)
            peak[k] = max(peak.get(k, 0), v)
        last = values
        if now-start >= args.seconds:
            break
        prev = now
        time.sleep(max(0, min(now+args.interval, start+args.seconds)-time.monotonic()))
        now = time.monotonic()
    table(first, peak, last)


if __name__ == '__main__':
    try:
        main()
    except (OSError, subprocess.SubprocessError, ValueError, KeyError, TypeError, OverflowError):
        sys.exit('Could not read a complete sample. Check access and the input format.')
