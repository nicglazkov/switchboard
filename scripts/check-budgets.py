#!/usr/bin/env python3
"""Measure memory, idle processor use, and response time for the server, helper,
and link program at rest and with 300 chats, and fail when any limit is passed.

Everything runs inside temporary folders with isolated HOME, ports below 32768 on
127.0.0.1, and fake hub/control addresses so a live Switchboard is never touched.

Usage:
  python3 scripts/check-budgets.py
  python3 scripts/check-budgets.py --json
  python3 scripts/check-budgets.py --measure-only
  python3 scripts/check-budgets.py --limits path/to/limits.json
  python3 scripts/check-budgets.py --node-bin native/target/release/switchboard-node
"""
import argparse
import importlib.util
import math
import http.client
import json
import os
import random
import re
import shutil
import socket
import statistics
import subprocess
import sys
import tempfile
import time
import uuid
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

# Default release limits (updated in docs/measurements.md).
# Each limit has headroom above the measured numbers so normal jitter passes
# while real regressions in memory, idle CPU, or list latency fail the build.
CHECKS = ROOT / 'scripts' / 'checks'
spec = importlib.util.spec_from_file_location('sb_footprint', CHECKS / 'footprint.py')
sampler = importlib.util.module_from_spec(spec)
spec.loader.exec_module(sampler)
POLICY = json.loads((ROOT / 'native/scripts/limits.json').read_text(encoding='utf-8'))
DEFAULT_LIMITS = {**POLICY['synthetic'], **POLICY['systems'][sampler.SYSTEM]['synthetic']}


def readings(path, notes):
    """Keep good rows either side of an interrupted write. Staging stays strict."""
    try:
        if path.is_symlink() or not path.is_file():
            raise OSError
        with path.open('rb') as stream:
            for line in stream:
                try:
                    row = json.loads(line.decode('utf-8-sig'))
                    if not isinstance(row, dict):
                        raise ValueError
                    yield row
                except (ValueError, RecursionError):
                    if notes is None:
                        raise
                    notes.add(path.name + ' invalid row')
    except OSError:
        if notes is None:
            raise
        notes.add(path.name)


def evidence(folder, build, peaks=None, *, baseline=False, notes=None):
    """Require complete evidence for staging. At release check each available reading."""
    failures = []
    for system, policy in POLICY['systems'].items():
        previous = None
        for row in readings(folder / (system + '.jsonl'), notes):
            elapsed = row.get('seconds')
            if (row.get('system') != system or str(row.get('build')) != build
                    or not sampler.numeric(elapsed) or not isinstance(row.get('parts', {}), dict)
                    or (previous is not None and previous >= elapsed)):
                if notes is None:
                    raise ValueError('Wrong build or invalid sample')
                notes.add(f'{system} invalid or unrelated sample')
                continue
            if (previous is None and elapsed != 0) or (previous is not None and elapsed > previous + 35):
                if notes is None:
                    raise ValueError('Missing intervals')
                notes.add(f'{system} sampling intervals')
            scope = system
            arch = row.get('arch')
            chats = row.get('chats')
            workload = row.get('workload')
            if isinstance(arch, str) and re.fullmatch('[A-Za-z0-9_.-]{1,32}', arch):
                scope += ' ' + arch
            # A label we don't know says nothing about how busy it was, so its processor time isn't judged.
            odd = 'workload' in row and workload not in ('idle', 'busy', 'hidden')
            if odd:
                if notes is None:
                    raise ValueError('Invalid workload')
                notes.add(f'{system} workload')
            elif workload:
                scope += ' ' + workload
            if type(chats) is int and 0 <= chats <= sys.maxsize:
                scope += f' {chats} chats'
            parts = row.get('parts', {})
            if notes is None and parts.keys() - set(sampler.PARTS):
                raise ValueError('Invalid parts')
            for part in sampler.PARTS:
                values = parts.get(part, {})
                if not isinstance(values, dict):
                    if notes is None:
                        raise ValueError('Invalid sample')
                    notes.add(f'{system} {part} sample')
                    continue
                for key in sampler.FIELDS:
                    value = values.get(key)
                    if value is not None and (not sampler.numeric(value)
                                              or (key == 'processes' and type(value) is not int)):
                        if notes is None:
                            raise ValueError('Invalid counter')
                        notes.add(f'{system} {part} {key}')
                        continue
                    if key == 'cpu_pct' and (elapsed == 0 or odd or workload == 'busy'):
                        continue
                    if value is None or (part == 'desktop' and key == 'processes' and value == 0):
                        if notes is not None:
                            notes.add(f'{system} {part} {key}')
                            continue
                        if key not in values or key == 'processes':
                            raise ValueError('Incomplete sample or desktop missing')
                    if key not in policy['live']:
                        continue
                    limit = policy['live'][key]
                    if peaks is not None and sampler.numeric(value):
                        metric = f'{scope} {part} {key}'
                        peaks[metric] = max(value, peaks.get(metric, value))
                    if baseline and not sampler.numeric(value):
                        raise ValueError('Unavailable earlier counter')
                    if not sampler.numeric(value) or value > limit:
                        failures.append(f'{system} {part} {key} above {limit} ({value})')
            previous = elapsed
        if previous is None or previous < 60:
            if notes is None:
                raise ValueError('Sample at least one minute')
            notes.add(f'{system} full minute of samples')
    try:
        path = folder / 'linux.json'
        if path.is_symlink() or not path.is_file():
            raise OSError
        report = json.loads(path.read_text(encoding='utf-8-sig'))
        if (not isinstance(report, dict) or report.get('system') != 'linux'
                or str(report.get('build')) != build or not isinstance(report.get('measured'), dict)):
            raise ValueError('Invalid benchmark or wrong build')
    except (ValueError, OSError, RecursionError):
        if notes is None:
            raise
        notes.add('Linux benchmark')
        return sorted(set(failures))
    limits = {**POLICY['synthetic'], **POLICY['systems']['linux']['synthetic']}
    measured = report['measured']
    if baseline:
        # Older releases predate the warm-list counters. Compare only what they recorded.
        for key in ('helper_20_transcript_reopens', 'helper_20_child_starts'):
            if key not in measured:
                limits.pop(key, None)
    if notes is not None:
        duration = measured.get('soak_elapsed_s')
        if not baseline and (not sampler.numeric(duration) or duration < 8 * 3600):
            notes.add('Linux overnight run')
        for key in limits:
            value = measured.get(key)
            if not valid_peak('linux benchmark ' + key, value):
                if not baseline or key in measured or not key.startswith('soak_'):
                    notes.add('Linux benchmark ' + key)
                measured.pop(key, None)
    if baseline and check_limits(measured, dict.fromkeys(limits, math.inf), required=notes is None):
        raise ValueError('Incomplete earlier benchmark')
    if peaks is not None:
        # The overnight run reports these even though they have no separate
        # ceiling. Keep the counts for comparison without requiring old builds
        # to have recorded them.
        for key in ('soak_open_files', 'soak_files', 'soak_programs', 'soak_rss_mb', 'soak_cpu_pct', 'soak_disk_mb'):
            if sampler.numeric(measured.get(key)):
                peaks['linux benchmark ' + key] = measured[key]
        for key in limits:
            if key in measured:
                peaks['linux benchmark ' + key] = measured[key]
    failures.extend(check_limits(measured, limits, required=notes is None))
    return sorted(set(failures))


def earlier_build(folder, build):
    old = str(json.loads((folder / 'linux.json').read_text(encoding='utf-8'))['build'])
    if not old.isdigit() or int(old) >= int(build):
        raise ValueError('Expected an earlier build')
    return old


def stage_previous(folder, build, source):
    """Copy only the named samples. Repeated publication checks never replace a baseline."""
    names = ['linux.json'] + [system + '.jsonl' for system in POLICY['systems']]
    prior = folder / 'previous'
    with tempfile.TemporaryDirectory(dir=folder, prefix='.previous-') as tmp:
        staged = Path(tmp) / 'samples'
        staged.mkdir(mode=0o700)
        for name in names:
            src = source / name
            if src.is_symlink() or not src.is_file():
                raise ValueError('Expected regular sample files')
            shutil.copyfile(src, staged / name)
        old = earlier_build(staged, build)
        evidence(staged, old, baseline=True)
        if prior.is_symlink():
            raise ValueError('Expected a private previous directory')
        if prior.exists():
            if any((prior / n).is_symlink() or not (prior / n).is_file()
                   or (prior / n).read_bytes() != (staged / n).read_bytes() for n in names):
                raise ValueError('Different evidence already staged')
        else:
            staged.rename(prior)
    print(f'Previous release samples ready for build {old}.')


def package_sizes(folder):
    sizes = {}
    for path in folder.iterdir():
        if path.is_symlink() or not path.is_file():
            continue
        if path.name not in ('sb.py', 'get-server.sh') and not re.fullmatch(r'(?i)switchboard[-.][a-z0-9_.-]+', path.name):
            continue
        name = re.sub(r'\d+\.\d+\.\d+(?=\.(exe|dmg)$)', 'VERSION', path.name)
        sizes['download bytes ' + name] = path.stat().st_size
    return sizes


def saved_peaks(path, build):
    try:
        if not path.is_symlink() and path.is_file():
            data = json.loads(path.read_text(encoding='utf-8'))
            old = data['build']
            if isinstance(old, str) and old.isascii() and old.isdigit() and int(old) < int(build):
                if isinstance(data['peaks'], dict):
                    return old, {k: v for k, v in data['peaks'].items() if valid_peak(k, v)}
    except (ValueError, TypeError, KeyError, OSError, RecursionError):
        pass
    return None, {}


def valid_peak(key, value):
    return (sampler.numeric(value) or (key.startswith('linux benchmark soak_')
            and type(value) in (int, float) and value < 0 and sampler.numeric(-value)))


def release_check(folder, build, packages=None, snapshot=None, last=None, *, gaps=None):
    current = {}
    missing = set()
    failures = evidence(folder, build, current, notes=missing) if folder else []
    if not folder:
        missing.add('live samples and Linux benchmark')
    if packages:
        try:
            sizes = package_sizes(packages)
            if not sizes:
                missing.add('download sizes')
            current.update(sizes)
        except OSError:
            missing.add('download sizes')
    if snapshot:
        try:
            with tempfile.TemporaryDirectory(dir=snapshot.parent) as tmp:
                pending = Path(tmp) / 'measurements'
                pending.write_text(json.dumps(dict(build=build, peaks=current)), encoding='utf-8')
                pending.replace(snapshot)
        except OSError:
            failures.append('Could not save this release’s measurements.')
    if gaps is not None:
        gaps.update(missing)
    if missing:
        print('Not measured for this build: ' + ', '.join(sorted(missing)) + '.')
    source = os.environ.get('SB_PREVIOUS_BUDGET_DIR')
    prior = Path(source) if source else (folder / 'previous' if folder else None)
    published, stored = saved_peaks(last, build) if last else (None, {})
    builds = set()
    if prior and not prior.is_symlink() and prior.is_dir():
        benchmark = prior / 'linux.json'
        if not benchmark.is_symlink() and benchmark.is_file():
            try:
                builds.add(str(json.loads(benchmark.read_text(encoding='utf-8-sig'))['build']))
            except (ValueError, OSError, KeyError, TypeError, RecursionError):
                pass
        for system in POLICY['systems']:
            for row in readings(prior / (system + '.jsonl'), set()):
                if row.get('system') == system and 'build' in row:
                    builds.add(str(row['build']))
    old = next(iter(builds), '')
    if ((not published or published == old) and len(builds) == 1 and old.isascii()
            and old.isdigit() and len(old) <= 20 and int(old) < int(build)):
        peaks = stored if published == old else {}
        missing = set()
        evidence(prior, old, peaks, baseline=True, notes=missing)
        if missing:
            print('Previous measurements incomplete. Comparing shared readings only.')
    elif published:
        old, peaks = published, stored
    else:
        if gaps is not None:
            gaps.add('previous release')
        print('No previous release samples for comparison.')
        return failures
    if not current.keys() & peaks.keys():
        if gaps is not None:
            gaps.add('matching previous measurements')
        print('No matching measurements for comparison.')
    for metric, delta in sorted(growth(current, peaks).items()):
        label = metric if metric.startswith(('linux benchmark ', 'download bytes ')) else metric + ' peak'
        print(f'{label} grew by {delta} since build {old}.')
    return failures


METRIC_LABELS = {
    'server_start_ms': 'Time to first successful server response (ms)',
    'server_300_disk_mb': 'Server temporary home with 300 chats (MB)',
    'server_rest_rss_mb': 'Server at rest, memory (MB)',
    'server_rest_cpu_pct': 'Server at rest, idle CPU (%)',
    'server_rest_sessions_ms': 'Server at rest, /api/sessions median (ms)',
    'server_300_rss_mb': 'Server with 300 chats, memory (MB)',
    'server_300_cpu_pct': 'Server with 300 chats, idle CPU (%)',
    'server_300_sessions_ms': 'Server with 300 chats, /api/sessions median (ms)',
    'helper_rest_rss_mb': 'Helper launcher at rest, memory (MB)',
    'helper_rest_cpu_pct': 'Helper launcher at rest, idle CPU (%)',
    'helper_rest_list_ms': 'Helper at rest, list_sessions warm median (ms)',
    'helper_20_transcript_reopens': 'Warm list with 20 unchanged chats, transcript opens',
    'helper_20_child_starts': 'Warm list with 20 unchanged chats, child processes',
    'helper_300_rss_mb': 'Helper with 300 chats, peak memory (MB)',
    'helper_300_list_ms': 'Helper with 300 chats, list_sessions warm median (ms)',
    'node_rest_rss_mb': 'Link program at rest, memory (MB)',
    'node_rest_cpu_pct': 'Link program at rest, idle CPU (%)',
    'node_rest_status_ms': 'Link program at rest, /status median (ms)',
}


def pick_port(low=18000, high=31000):
    """Pick an unused TCP port on 127.0.0.1 below 32768."""
    rng = random.Random()
    for _ in range(80):
        port = rng.randint(low, high)
        with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
            s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
            try:
                s.bind(('127.0.0.1', port))
                return port
            except OSError:
                continue
    raise RuntimeError('could not find a free port below 32768')


def parse_ps_time(raw):
    """Parse ps time field like '0:01.23', '12:34', or '1-02:03:04' into seconds."""
    text = raw.strip()
    days = 0
    if '-' in text:
        d, text = text.split('-', 1)
        days = int(d)
    parts = text.split(':')
    if len(parts) == 2:
        mins, secs = int(parts[0]), float(parts[1])
        hours = 0
    elif len(parts) == 3:
        hours, mins, secs = int(parts[0]), int(parts[1]), float(parts[2])
    else:
        return float(text)
    return days * 86400 + hours * 3600 + mins * 60 + secs


def proc_stats(pid):
    """Return (rss_mb, cpu_seconds) for a running process using ps."""
    if sys.platform == 'linux':
        # ps truncates CPU time to whole seconds on Linux, hiding idle use.
        stat = Path(f'/proc/{pid}/stat').read_bytes().rsplit(b') ', 1)[1].split()
        return (int(stat[21]) * os.sysconf('SC_PAGE_SIZE') / 2**20,
                (int(stat[11]) + int(stat[12])) / os.sysconf('SC_CLK_TCK'))
    out = subprocess.check_output(
        ['ps', '-p', str(pid), '-o', 'rss=,time='],
        text=True,
        stderr=subprocess.DEVNULL,
    ).strip()
    if not out:
        raise RuntimeError(f'process {pid} exited before measurement')
    rss_kb, cpu_str = out.split(None, 1)
    return int(rss_kb) / 1024.0, parse_ps_time(cpu_str)


def sample_idle(pid, duration_s=3.0):
    """Sample memory (MB) and average CPU (% of one core) over duration_s."""
    rss0, cpu0 = proc_stats(pid)
    t0 = time.monotonic()
    time.sleep(duration_s)
    rss1, cpu1 = proc_stats(pid)
    elapsed = max(0.001, time.monotonic() - t0)
    cpu_pct = max(0.0, (cpu1 - cpu0) / elapsed * 100.0)
    return round(max(rss0, rss1), 2), round(cpu_pct, 2)


def stop_proc(proc):
    if proc is None or proc.poll() is not None:
        return
    proc.terminate()
    try:
        proc.wait(timeout=5)
    except subprocess.TimeoutExpired:
        proc.kill()
        proc.wait(timeout=5)


def make_live_json(total_chats):
    """Build a synthetic live.json payload for fakefleet.py with 0 or N chats."""
    now = time.time()
    specs = [
        ('studio', 'Studio', 'Desktop/Claude', 'mac'),
        ('laptop', 'Laptop', 'Desktop/Claude', 'mac'),
        ('tower', 'Tower', 'Documents/code', 'windows'),
    ]
    per_machine = total_chats // len(specs)
    rem = total_chats % len(specs)
    machines = []
    for mi, (name, label, root, os_name) in enumerate(specs):
        count = per_machine + (1 if mi < rem else 0)
        sessions = []
        for i in range(count):
            t = now - (i * 7200 + mi * 120)
            # Every 10 chats share a topic and folder across days so thread
            # folding runs on a realistic mix of threads and standalone chats.
            topic = i % 10
            sessions.append({
                'sid': str(uuid.uuid5(uuid.NAMESPACE_DNS, f'budget-{name}-{i}')),
                'title': f'Project task {topic} build fix review',
                'folder': f'repo-{topic}',
                'cwd': f'/tmp/repo-{topic}',
                'ctx': 50000 + topic * 15000,
                'cold': i >= 5,
                'mtime': t,
                'active': t,
                'started': t - 1800,
                'kind': 'background',
                'status': 'busy' if i < 2 else 'idle',
                'state': 'working' if i < 2 else 'idle',
                'model': 'claude-opus-4-6',
                'agent': 'claude',
            })
        machines.append({
            'name': name,
            'label': label,
            'root': root,
            'os': os_name,
            'sessions': sessions,
            'replaced': [],
            'limits': {
                'five_hour': 18,
                'five_hour_reset': now + 9000,
                'seven_day': 32,
                'seven_day_reset': now + 345600,
                'updated': now,
            },
        })
    return {'now': now, 'machines': machines}


def wait_http(port, path, expect_codes=(200,), timeout_s=15.0):
    deadline = time.monotonic() + timeout_s
    last_err = None
    while time.monotonic() < deadline:
        conn = None
        try:
            conn = http.client.HTTPConnection('127.0.0.1', port, timeout=2.0)
            conn.request('GET', path, headers={'Host': f'127.0.0.1:{port}'})
            resp = conn.getresponse()
            body = resp.read()
            if resp.status in expect_codes:
                return resp.status, body
            last_err = f'status {resp.status}'
        except OSError as e:
            last_err = str(e)
        finally:
            if conn is not None:
                conn.close()
        time.sleep(0.1)
    raise RuntimeError(f'127.0.0.1:{port}{path} not ready in {timeout_s}s ({last_err})')


def time_http(port, path, n=10, expect_codes=(200,)):
    samples = []
    for _ in range(n):
        t0 = time.perf_counter()
        conn = http.client.HTTPConnection('127.0.0.1', port, timeout=10.0)
        try:
            conn.request('GET', path, headers={'Host': f'127.0.0.1:{port}'})
            resp = conn.getresponse()
            resp.read()
            if resp.status not in expect_codes:
                raise RuntimeError(f'GET {path} returned {resp.status}')
        finally:
            conn.close()
        samples.append((time.perf_counter() - t0) * 1000.0)
    return round(statistics.median(samples), 2)


def isolated_env(home_dir, extra=None):
    env = {
        'PATH': os.environ.get('PATH', '/usr/bin:/bin'),
        'HOME': str(home_dir),
        'TMPDIR': str(home_dir / 'tmp'),
        'SB_HOME': str(home_dir / '.claude' / 'switchboard'),
        'SWITCHBOARD_CONFIG_DIR': str(home_dir / '.config' / 'switchboard'),
        'SWITCHBOARD_HUB_URL': 'http://127.0.0.1:1',
        'SWITCHBOARD_NODE_CONTROL': '127.0.0.1:1',
        'SWITCHBOARD_NODE_API_TARGET': '127.0.0.1:1',
        'SWITCHBOARD_NODE_HUB_FORWARD': '127.0.0.1:1',
        'PYTHONUNBUFFERED': '1',
    }
    (home_dir / 'tmp').mkdir(parents=True, exist_ok=True)
    if extra:
        env.update(extra)
    return env


def footprint(pid, root):
    files, size = 0, 0

    def failed(error):
        raise error

    for folder, _, names in os.walk(root, onerror=failed):
        for name in names:
            path = Path(folder) / name
            if not path.is_symlink():
                try:
                    size += path.stat().st_size
                except FileNotFoundError:
                    continue
                files += 1
    parents = subprocess.check_output(['ps', '-e', '-o', 'ppid='], text=True).split()
    rss, cpu = proc_stats(pid)
    return dict(rss=rss, cpu_seconds=cpu, files=files, children=parents.count(str(pid)), disk=round(size / 1e6, 3))


def open_files(pid):
    if sys.platform == 'linux':
        return len(os.listdir(f'/proc/{pid}/fd'))
    output = sampler.read('/usr/sbin/lsof', '-nP', '-p', str(pid), '-Ff')
    return len(re.findall(r'^f\d+', output, re.M))


def soak_fleet(proc, ctrl, port, seconds):
    # The tower stays awake to serve a different transcript on each fresh connection.
    flags = [ctrl / 'empty-studio', ctrl / 'off-laptop', ctrl / 'sleep-studio']
    before = footprint(proc.pid, ctrl.parent)
    descriptors = open_files(proc.pid)
    start = time.monotonic()
    cycle = 0
    result = {}
    try:
        while time.monotonic() - start < seconds:
            if proc.poll() is not None:
                raise RuntimeError('Test fleet exited during soak')
            for i, flag in enumerate(flags):
                if cycle % 4 == i:
                    flag.touch()
                else:
                    flag.unlink(missing_ok=True)
            time_http(port, '/api/sessions', n=2)
            sid = uuid.uuid5(uuid.NAMESPACE_DNS, f'budget-tower-{cycle % 100}')
            time_http(port, f'/api/transcript/tower/{sid}', n=1)
            time.sleep(max(0, min(6, start + seconds - time.monotonic())))
            cycle += 1
    finally:
        for flag in flags:
            flag.unlink(missing_ok=True)
    if seconds >= 24:
        for action in ('empty', 'drop', 'sleep'):
            if not (ctrl / ('saw-' + action)).exists():
                raise RuntimeError('Test fleet missed the ' + action + ' phase')
    for action in ('empty', 'drop', 'sleep'):
        (ctrl / ('saw-' + action)).unlink(missing_ok=True)
    time.sleep(5)
    time_http(port, '/api/sessions', n=2)
    for machine in ('studio', 'laptop'):
        sid = uuid.uuid5(uuid.NAMESPACE_DNS, f'budget-{machine}-0')
        time_http(port, f'/api/transcript/{machine}/{sid}', n=1)
    after = footprint(proc.pid, ctrl.parent)
    remaining = open_files(proc.pid)
    elapsed = time.monotonic() - start
    for key in ('rss', 'children', 'files', 'disk'):
        result['soak_start_' + key] = before[key]
    result.update(soak_start_open_files=descriptors, soak_open_files=remaining,
                  soak_open_files_growth=remaining - descriptors,
                  soak_start_programs=1 + before['children'], soak_programs=1 + after['children'],
                  soak_cycles=cycle, soak_elapsed_s=round(elapsed, 2), soak_rss_mb=after['rss'],
                  soak_cpu_pct=round(100 * (after['cpu_seconds'] - before['cpu_seconds']) / elapsed, 3),
                  soak_rss_growth_mb=round(after['rss'] - before['rss'], 2),
                  soak_files_growth=after['files'] - before['files'],
                  soak_child_growth=after['children'] - before['children'],
                  soak_files=after['files'], soak_children=after['children'], soak_disk_mb=after['disk'])
    return result


def measure_server(total_chats, idle_s=3.0, soak_seconds=0):
    with tempfile.TemporaryDirectory(prefix='sb-budget-srv-') as td:
        td = Path(td)
        home = td / 'home'
        ctrl = td / 'ctrl'
        home.mkdir()
        ctrl.mkdir()
        live = td / 'live.json'
        live.write_text(json.dumps(make_live_json(total_chats)), encoding='utf-8')
        port = pick_port()
        env = isolated_env(home, {'LAB_POLL': '2' if soak_seconds else '20',
                                   'LAB_SOAK': '1' if soak_seconds else '0'})
        start = time.monotonic()
        proc = subprocess.Popen(
            [
                sys.executable,
                str(ROOT / 'scripts' / 'lab' / 'fakefleet.py'),
                str(ROOT),
                str(live),
                str(port),
                '127.0.0.1',
                str(ctrl),
            ],
            env=env,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        try:
            wait_http(port, '/api/sessions', expect_codes=(200,), timeout_s=20.0)
            startup = (time.monotonic() - start) * 1000
            # Warm one request so lazy caches settle before timing.
            time_http(port, '/api/sessions', n=2)
            sess_ms = time_http(port, '/api/sessions', n=10)
            rss_mb, cpu_pct = sample_idle(proc.pid, duration_s=idle_s)
            disk = footprint(proc.pid, td)['disk']
            extra = soak_fleet(proc, ctrl, port, soak_seconds) if soak_seconds else {}
            return rss_mb, cpu_pct, sess_ms, round(startup, 2), disk, extra
        finally:
            stop_proc(proc)


def measure_helper_rest(idle_s=3.0):
    """Measure resident launcher RSS/CPU and 0-chat list_sessions latency."""
    with tempfile.TemporaryDirectory(prefix='sb-budget-hlp0-') as td:
        td = Path(td)
        home = td / 'home'
        home.mkdir()
        env = isolated_env(home)
        proc = subprocess.Popen(
            [sys.executable, str(ROOT / 'agent' / 'sb.py'), 'launcher'],
            env=env,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        try:
            beat = home / '.claude' / 'switchboard' / 'queue' / '.launcher'
            deadline = time.monotonic() + 10.0
            while not beat.exists() and time.monotonic() < deadline:
                if proc.poll() is not None:
                    raise RuntimeError('helper launcher exited before becoming ready')
                time.sleep(0.05)
            if not beat.exists():
                raise RuntimeError('No launcher heartbeat before measurement')
            time.sleep(0.5)
            rss_mb, cpu_pct = sample_idle(proc.pid, duration_s=idle_s)
        finally:
            stop_proc(proc)
        list_ms, _ = measure_helper_list_child(home, env, num_chats=0)
        return rss_mb, cpu_pct, list_ms


def measure_helper_list_child(home, env, num_chats):
    """Run sb.list_sessions in a fresh child process and report warm median ms and peak RSS."""
    proj = home / '.claude' / 'projects' / '-tmp-repo-0'
    proj.mkdir(parents=True, exist_ok=True)
    now = time.time()
    agents = []
    for i in range(num_chats):
        sid = str(uuid.uuid5(uuid.NAMESPACE_DNS, f'hlp-budget-{i}'))
        if num_chats == 20:
            agents.append(dict(sessionId=sid, kind='background', id=sid[:8], status='busy'))
        p = proj / f'{sid}.jsonl'
        folder_idx = i % 10
        lines = [
            json.dumps({
                'type': 'user',
                'sessionId': sid,
                'cwd': f'/tmp/repo-{folder_idx}',
                'timestamp': '2026-12-27T10:00:00.000Z',
                'message': {'role': 'user', 'content': f'Work on task {i} in repo-{folder_idx}'},
            }),
            json.dumps({
                'type': 'assistant',
                'sessionId': sid,
                'timestamp': '2026-12-27T10:01:00.000Z',
                'message': {
                    'role': 'assistant',
                    'model': 'claude-opus-4-6',
                    'usage': {
                        'input_tokens': 1200,
                        'cache_read_input_tokens': 45000,
                        'cache_creation_input_tokens': 500,
                        'output_tokens': 300,
                    },
                    'content': [{'type': 'text', 'text': f'Finished task {i}.'}],
                },
            }),
        ]
        p.write_text('\n'.join(lines) + '\n', encoding='utf-8')
        ts = now - 60 - i * 120  # (a file written just now is read again on purpose)
        os.utime(p, (ts, ts))

    probe = '\n'.join([
        'import json, resource, statistics, sys, time',
        f'sys.path.insert(0, {str(ROOT / "agent")!r})',
        'import sb',
        'now = time.time()',
        f'agents = {agents!r}',
        'if agents: sb._task_roots = lambda: ([], [])',
        # A slow first pass may normally defer some cold schedule scans. Finish
        # warming the fixture before measuring, then restore the production limit.
        'limit = sb.SCHED_POLL_S',
        'if agents: sb.SCHED_POLL_S = float("inf")',
        'sb.list_sessions(now, agents, procs={})',
        'sb.SCHED_POLL_S = limit',
        'counts = dict(opens=0, starts=0)',
        'def audit(event, args):',
        '    if event == "open" and str(args[0]).endswith(".jsonl"): counts["opens"] += 1',
        '    if event == "subprocess.Popen": counts["starts"] += 1',
        'if agents: sys.addaudithook(audit)',
        'samples = []',
        'for _ in range(7):',
        '    t0 = time.perf_counter()',
        '    rows = sb.list_sessions(now, agents, procs={})',
        '    if agents and {r["sid"] for r in rows} != {a["sessionId"] for a in agents}: raise RuntimeError("Incomplete warm list")',
        '    samples.append((time.perf_counter() - t0) * 1000.0)',
        'ru = resource.getrusage(resource.RUSAGE_SELF).ru_maxrss',
        'rss_mb = (ru / (1024.0 * 1024.0)) if sys.platform == "darwin" else (ru / 1024.0)',
        'print(json.dumps({"list_ms": round(statistics.median(samples), 2), "rss_mb": round(rss_mb, 2), **counts}))',
    ])
    out = subprocess.check_output([sys.executable, '-c', probe], env=env, text=True).strip()
    res = json.loads(out)
    if agents:
        return res['opens'], res['starts']
    return res['list_ms'], res['rss_mb']


def measure_helper_300():
    with tempfile.TemporaryDirectory(prefix='sb-budget-hlp300-') as td:
        td = Path(td)
        home = td / 'home'
        home.mkdir()
        env = isolated_env(home)
        return measure_helper_list_child(home, env, num_chats=300)


def find_node_bin(explicit=None):
    if explicit:
        p = Path(explicit)
        return p if p.is_file() else None
    for cand in (
        ROOT / 'native' / 'target' / 'release' / 'switchboard-node',
        ROOT / 'native' / 'target' / 'debug' / 'switchboard-node',
    ):
        if cand.is_file():
            return cand
    found = shutil.which('switchboard-node')
    return Path(found) if found else None


def measure_node(node_bin, idle_s=3.0):
    with tempfile.TemporaryDirectory(prefix='sb-budget-node-') as td:
        td = Path(td)
        home = td / 'home'
        cfg = home / '.config' / 'switchboard'
        cfg.mkdir(parents=True)
        port = pick_port()
        env = isolated_env(home, {
            'SWITCHBOARD_NODE_CONTROL': f'127.0.0.1:{port}',
            'SWITCHBOARD_NODE_CONFIG': str(cfg / 'node.json'),
            'SWITCHBOARD_SB': str(ROOT / 'agent' / 'sb.py'),
        })
        proc = subprocess.Popen(
            [str(node_bin), 'run'],
            env=env,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        try:
            # With keys off, /status answers 503 JSON on the control socket.
            wait_http(port, '/status', expect_codes=(200, 503), timeout_s=15.0)
            status_ms = time_http(port, '/status', n=10, expect_codes=(200, 503))
            rss_mb, cpu_pct = sample_idle(proc.pid, duration_s=idle_s)
            return rss_mb, cpu_pct, status_ms
        finally:
            stop_proc(proc)


def check_limits(measured, limits=None, required=False):
    """Compare measured metrics against limits. Returns list of failure strings."""
    limits = DEFAULT_LIMITS if limits is None else limits
    failures = []
    for key, limit in limits.items():
        if limit is None:
            continue
        if key not in measured:
            if required and not key.startswith('soak_'):
                failures.append(f'Missing {key}')
            continue
        if type(measured[key]) not in (int, float) or not math.isfinite(measured[key]) or (measured[key] < 0 and not key.startswith('soak_')):
            failures.append(f'Invalid {key}')
            continue
        val = measured[key]
        if val > limit:
            label = METRIC_LABELS.get(key, key)
            failures.append(f'{label}: {val} exceeds limit {limit} ({key})')
    return failures


def run_all(node_bin=None, skip_node=False, idle_s=3.0, soak_seconds=0):
    measured = {}
    s0_rss, s0_cpu, s0_ms, startup, _, _ = measure_server(0, idle_s=idle_s)
    measured['server_start_ms'] = startup
    measured['server_rest_rss_mb'] = s0_rss
    measured['server_rest_cpu_pct'] = s0_cpu
    measured['server_rest_sessions_ms'] = s0_ms

    s3_rss, s3_cpu, s3_ms, _, disk, extra = measure_server(300, idle_s=idle_s, soak_seconds=soak_seconds)
    measured.update(extra)
    measured['server_300_disk_mb'] = disk
    measured['server_300_rss_mb'] = s3_rss
    measured['server_300_cpu_pct'] = s3_cpu
    measured['server_300_sessions_ms'] = s3_ms

    h0_rss, h0_cpu, h0_ms = measure_helper_rest(idle_s=idle_s)
    measured['helper_rest_rss_mb'] = h0_rss
    measured['helper_rest_cpu_pct'] = h0_cpu
    measured['helper_rest_list_ms'] = h0_ms

    with tempfile.TemporaryDirectory(prefix='sb-budget-hlp20-') as td:
        home = Path(td)
        opens, starts = measure_helper_list_child(home, isolated_env(home), num_chats=20)
        measured['helper_20_transcript_reopens'] = opens
        measured['helper_20_child_starts'] = starts

    h3_ms, h3_rss = measure_helper_300()
    measured['helper_300_rss_mb'] = h3_rss
    measured['helper_300_list_ms'] = h3_ms

    if not skip_node:
        resolved = find_node_bin(node_bin)
        if resolved is None:
            raise RuntimeError(
                'switchboard-node binary not found; build with '
                '`cargo build -p sb-node --bin switchboard-node` or pass --node-bin / --skip-node'
            )
        n_rss, n_cpu, n_ms = measure_node(resolved, idle_s=idle_s)
        measured['node_rest_rss_mb'] = n_rss
        measured['node_rest_cpu_pct'] = n_cpu
        measured['node_rest_status_ms'] = n_ms

    return measured


def growth(measured, previous):
    return {k: round(v - previous[k], 3) for k, v in measured.items()
            if isinstance(v, (float, int)) and isinstance(previous.get(k), (float, int)) and v > previous[k]}


def main(argv=None):
    ap = argparse.ArgumentParser(description='Check Switchboard memory, CPU, and latency budgets.')
    ap.add_argument('--json', action='store_true', help='Print JSON report.')
    ap.add_argument('--measure-only', action='store_true', help='Print measurements without failing on limits.')
    duration = ap.add_mutually_exclusive_group()
    duration.add_argument('--soak-smoke', action='store_true', help='Try two 24-second fleet cycles.')
    duration.add_argument('--overnight', action='store_true', help='Cycle the synthetic fleet for eight hours.')
    ap.add_argument('--previous', type=Path, help='Previous release JSON from this command.')
    ap.add_argument('--reason', help='Written explanation for any relaxed limit.')
    ap.add_argument('--limits', help='Optional JSON file overriding metric limits.')
    ap.add_argument('--node-bin', help='Path to switchboard-node binary.')
    ap.add_argument('--skip-node', action='store_true', help='Skip switchboard-node checks.')
    ap.add_argument('--idle-seconds', type=float, default=3.0, help='Idle sampling window in seconds (default 3.0).')
    ap.add_argument('--build', default=os.environ.get('SB_BUILD', ''))
    ap.add_argument('--release', help='Check saved build evidence in SB_BUDGET_DIR.')
    ap.add_argument('--exception', type=Path, default=os.environ.get('SB_BUDGET_EXCEPTION'),
                    help='Written exception for missing evidence, with build and reason in JSON.')
    ap.add_argument('--packages', type=Path, default=os.environ.get('SB_BUDGET_PACKAGES') or None)
    ap.add_argument('--snapshot', type=Path)
    ap.add_argument('--last', type=Path, default=os.environ.get('SB_BUDGET_LAST') or None)
    ap.add_argument('--stage-previous', type=Path, help='Copy an earlier measurement directory into SB_BUDGET_DIR/previous.')
    args = ap.parse_args(argv)
    if args.stage_previous and (not args.release or not os.environ.get('SB_BUDGET_DIR')):
        ap.error('Staging needs --release BUILD and SB_BUDGET_DIR.')
    if args.release is not None:
        if not args.release.isdigit():
            ap.error('Supply the candidate build number.')
        try:
            folder = Path(os.environ['SB_BUDGET_DIR']) if os.environ.get('SB_BUDGET_DIR') else None
            if args.stage_previous:
                stage_previous(folder, args.release, args.stage_previous)
            gaps = set()
            failed = release_check(folder, args.release, args.packages, args.snapshot, args.last, gaps=gaps)
            if gaps:
                detail = ', '.join(sorted(gaps))
                if args.exception:
                    note = json.loads(args.exception.read_text(encoding='utf-8'))
                    if (not isinstance(note, dict) or str(note.get('build')) != args.release
                            or not isinstance(note.get('reason'), str) or not note['reason'].strip()):
                        ap.error('The written exception needs this build number and a reason.')
                    print(f"Build {args.release} exception for {detail}: {note['reason'].strip()}", file=sys.stderr)
                else:
                    failed.append('Missing measurements: ' + detail + '. Supply evidence or a written --exception.')
        except (OSError, KeyError, TypeError, ValueError, OverflowError):
            ap.error('Missing or invalid build measurements. See docs/measurements.md.')
        for line in failed:
            print(line, file=sys.stderr)
        return int(bool(failed))

    if not sampler.numeric(args.idle_seconds) or not args.idle_seconds:
        ap.error('Use a positive idle sampling interval.')
    limits = dict(DEFAULT_LIMITS)
    if args.limits:
        overrides = json.loads(Path(args.limits).read_text(encoding='utf-8'))
        if not isinstance(overrides, dict) or overrides.keys() - limits.keys():
            ap.error('Use only known measurement names in --limits.')
        limits.update(overrides)

    for k, v in DEFAULT_LIMITS.items():
        got = limits.get(k)
        if got is not None and not sampler.numeric(got):
            ap.error(f'Limit for {k} must be a number or null.')
        if (got is None or got > v) and not (args.reason or '').strip():
            ap.error('Explain relaxed limits with --reason.')
    previous = json.loads(args.previous.read_text(encoding='utf-8'))['measured'] if args.previous else {}
    measured = run_all(node_bin=args.node_bin, skip_node=args.skip_node, idle_s=args.idle_seconds,
                       soak_seconds=8 * 3600 if args.overnight else (48 if args.soak_smoke else 0))
    increases = growth(measured, previous)
    failures = [] if args.measure_only else check_limits(measured, {
        k: v for k, v in limits.items() if not (args.skip_node and k.startswith('node_'))
    }, required=True)

    if (args.overnight or args.soak_smoke) and not args.measure_only:
        failures.extend(f'Missing {k}' for k in limits if k.startswith('soak_') and k not in measured)
    if args.json:
        print(json.dumps({'system': sampler.SYSTEM, 'build': args.build, 'ok': not failures, 'measured': measured, 'limits': limits, 'failures': failures, 'growth': increases, 'reason': args.reason}, indent=2))
    else:
        for key, change in increases.items():
            print(f'[GREW] {key}: +{change}')
        for key, val in measured.items():
            lim = limits.get(key)
            status = 'OK' if (lim is None or val <= lim) else 'OVER'
            label = METRIC_LABELS.get(key, key)
            lim_str = f' (limit {lim})' if lim is not None else ''
            print(f'[{status:4s}] {label}: {val}{lim_str}')
        if failures:
            print('\nBudget check failed:', file=sys.stderr)
            for f in failures:
                print('  - ' + f, file=sys.stderr)

    return 1 if failures else 0


if __name__ == '__main__':
    sys.exit(main())
