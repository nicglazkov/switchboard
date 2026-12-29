"""Rehearse two upgrades and restores inside disposable, offline Linux containers."""
import argparse
import contextlib
import hashlib
import re
import select
import json
import os
from pathlib import Path
import shlex
import shutil
import subprocess
import sys
import tarfile
import urllib.request


def container(image):
    if not image or image.startswith('-'):
        raise ValueError('Choose a local image.')
    return ['docker', 'run', '--pull=never', '--rm', '-i', '--network=none', '--read-only',
            # no-new-privileges stops every program on hosts where AppArmor changes profile at start
            '--cap-drop=ALL', '--user=10001:10001',
            '--tmpfs=/tmp:rw,exec,nosuid,nodev,size=6g,mode=1777', '--workdir=/tmp',
            '-e', 'USER=fixture', '-e', 'HOME=/tmp/home', '-e', 'SWITCHBOARD_HUB_URL=http://127.0.0.1:1',
            '-e', 'SWITCHBOARD_NODE_CONTROL=http://127.0.0.1:1',
            '--entrypoint=python3', image, '-c', Path(__file__).read_text(encoding='utf-8'), 'inside']


def check_versions(expected, found):
    bad = [part for part in ('server', 'hub', 'helper', 'node') if found.get(part) != expected]
    if bad:
        raise ValueError('Wrong or missing version for ' + ', '.join(bad))
    print('Checked server, hub, helper and node', expected, flush=True)


def run(*cmd, **kw):
    return subprocess.run(cmd, check=True, timeout=180, **kw)


def restore(home, saved):
    # Keep the failed tree too. Nothing is removed or overlaid.
    if not (saved / 'ready').is_file():
        raise ValueError('No complete backup.')
    home.rename(home.with_name('after-update'))
    shutil.copytree(saved / 'home', home, symlinks=True)


def version(text):
    # Release kits can include the short commit in parentheses.
    match = re.fullmatch(r'(\d+\.\d+\.\d+)(?:\s+\([a-f0-9]+\))?', text.strip())
    if not match:
        raise ValueError('Invalid kit version.')
    return match.group(1)


def kit_version(path):
    with tarfile.open(path, 'r:gz') as archive:
        for entry in archive:
            if entry.isfile() and re.fullmatch(r'[^/]+/VERSION', entry.name):
                return version(archive.extractfile(entry).readline(256).decode())
    raise ValueError('Missing VERSION in ' + str(path))


def verify(home, kit):
    app = home / '.local/share/switchboard/app'
    expected = version((kit / 'VERSION').read_text(encoding='utf-8').splitlines()[0])
    downloads = app.parent / 'downloads/node'

    def live(route):
        with urllib.request.urlopen('http://127.0.0.1:' + route, timeout=10) as response:
            return json.load(response)['version']

    def server():
        if ((app / 'server/server.py').read_bytes() == (kit / 'server/server.py').read_bytes()
                and version((app / 'VERSION').read_text(encoding='utf-8').splitlines()[0]) == expected):
            return live('8130/api/server')

    def helper():
        if (app / 'agent/sb.py').read_bytes() == (downloads / 'sb.py').read_bytes() == (kit / 'agent/sb.py').read_bytes():
            result = run('python3', app / 'agent/sb.py', 'rpc', input='{"verb":"list"}', capture_output=True, text=True)
            if json.loads(result.stdout).get('ok'):
                return expected

    def binary(path):
        return run(path, '--version', capture_output=True, text=True).stdout.strip().split()[-1]

    def hub():
        if binary(home / '.local/bin/switchboard-hub') == expected:
            return live('8132/healthz')

    def node():
        target = Path.cwd() / 'check-node'
        shutil.copyfile(downloads / 'switchboard-node-linux', target)
        target.chmod(0o700)
        return binary(target)

    found = {}
    for check in (server, helper, hub, node):
        try:
            found[check.__name__] = check()
        except (OSError, subprocess.SubprocessError, ValueError, KeyError, IndexError, TypeError):
            found[check.__name__] = None
    check_versions(expected, found)


CHAT = """
import json, os, sys
for turn, line in enumerate(sys.stdin):
    print(json.dumps([sys.argv[1], os.getpid(), turn, line.strip()]), flush=True)
"""


def ask(chats, turn, action):
    for name, chat in chats.items():
        if chat.poll() is not None:
            raise ValueError(name + ' exited during ' + action)
        chat.stdin.write(action + '\n')
        chat.stdin.flush()
        if (not select.select([chat.stdout], [], [], 10)[0]
                or json.loads(chat.stdout.readline()) != [name, chat.pid, turn, action]):
            raise ValueError(name + ' lost its conversation during ' + action)


def seed_chats(home):
    samples = {'.claude/settings.json': b'{"env":{}}\n', '.codex/config.toml': b'# personal\n',
               '.claude/history.jsonl': b'{"display":"one"}\n', '.codex/history.jsonl': b'{"text":"two"}\n'}
    for name, data in samples.items():
        path = home / name
        path.parent.mkdir(exist_ok=True)
        with path.open('xb') as f:
            f.write(data)
    return samples


def live_processes(proc=Path('/proc')):
    # Only in the disposable container's private PID namespace. Ignore unreaped exits.
    live = set()
    for pid in proc.iterdir():
        if pid.name.isdecimal():
            try:
                state = (pid / 'stat').read_bytes().rsplit(b')', 1)[1].split()[0]
            except (FileNotFoundError, ProcessLookupError):
                continue
            if state not in (b'Z', b'X'):
                live.add(pid.name)
    return live


def check_uninstall(home, samples):
    programs = ['.local/bin/switchboard' + suffix for suffix in ('', '-hub', '-node')]
    programs += ['.local/share/switchboard/' + name for name in
                 ('app', 'app.new', 'app.old', 'downloads', 'downloads.new', 'downloads.old', 'env', 'python', 'no-service')]
    left = [name for name in programs if os.path.lexists(home / name)]
    if left:
        raise ValueError('Still installed: ' + ', '.join(left))
    check_personal(home, samples, 'Uninstall')


def check_personal(home, samples, action):
    for name, data in samples.items():
        path = home / name
        if path.is_symlink() or not path.is_file() or path.read_bytes() != data:
            raise ValueError(action + ' changed ' + name)
    marker = home / '.config/switchboard/rehearsal.txt'
    if marker.read_text(encoding='utf-8') != 'before':
        raise ValueError(action + ' changed a personal file.')


def inside():
    home = Path('/tmp/home')
    if not Path('/.dockerenv').exists() or Path.home() != home or Path.cwd() != home.parent or home.exists():
        raise ValueError('Use a new rehearsal container.')
    home.mkdir()
    with tarfile.open(fileobj=sys.stdin.buffer, mode='r|') as stream:
        for member in stream:
            if not member.isfile() or member.name not in ('old', 'new'):
                raise ValueError('Expected two server kits.')
            with open(member.name + '.tgz', 'xb') as f:
                shutil.copyfileobj(stream.extractfile(member), f)
    old, new = Path('old'), Path('new')
    for kit in (old, new):
        kit.mkdir()
        run('tar', '-xzf', str(kit) + '.tgz', '-C', kit, '--strip-components=1')
        for part in ('hub', 'node'):
            if not (kit / 'native/dist' / ('switchboard-' + part + '-linux')).is_file():
                raise ValueError('Use a kit with prebuilt Linux programs.')
    versions = [version((kit / 'VERSION').read_text(encoding='utf-8').splitlines()[0]) for kit in (old, new)]
    if tuple(map(int, versions[0].split('.'))) >= tuple(map(int, versions[1].split('.'))):
        raise ValueError('Expected an upgrade.')
    ctl = home / '.local/bin/switchboard'
    saved = Path('saved')
    def install(kit):
        run('bash', kit / 'scripts/install/install-server.sh', '--yes', '--no-link', '--no-service', '--no-setup', '--plain')
        verify(home, kit)
    samples = seed_chats(home)
    before = live_processes()
    install(old)
    run(ctl, 'stop')
    marker = home / '.config/switchboard/rehearsal.txt'
    marker.parent.mkdir(exist_ok=True, parents=True)
    marker.write_text('before', encoding='utf-8')
    saved.mkdir()
    shutil.copytree(home, saved / 'home', symlinks=True)
    (saved / 'ready').touch()
    run(ctl, 'start')
    with contextlib.ExitStack() as stack:
        chats = {}
        for name in ('chat-a', 'chat-b'):
            chat = stack.enter_context(subprocess.Popen(
                ['python3', '-u', '-c', CHAT, name], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True))
            stack.callback(chat.terminate)
            chats[name] = chat
        ask(chats, 0, 'before')
        install(new)
        ask(chats, 1, 'update')
        check_personal(home, samples, 'Update')
        marker.write_text('after')
        run(ctl, 'stop')
        restore(home, saved)
        run(ctl, 'start')
        verify(home, old)
        ask(chats, 2, 'restore')
        check_personal(home, samples, 'Restore')
    # Check the candidate, not the version we just rolled back to.
    install(new)
    result = run(ctl, 'uninstall', '--yes', capture_output=True, text=True)
    if '~/.config/switchboard' not in result.stdout.partition('Left on this computer:')[2]:
        raise ValueError('Uninstall did not name the retained settings folder.')
    check_uninstall(home, samples)
    if live_processes() - before:
        raise ValueError('A program is still running after uninstall.')
    # The installed command removed itself. Repeat from the same candidate kit.
    run('bash', new / 'scripts/install/install-server.sh', '--plain', '--uninstall', '--yes')
    check_uninstall(home, samples)
    if live_processes() - before:
        raise ValueError('A program is still running after a second uninstall.')


def by_hand(folder):
    def key(path):
        return tuple(map(int, path.name.split('.')))
    older = sorted((d for d in folder.parent.iterdir()
                    if re.fullmatch(r'\d+\.\d+\.\d+', d.name) and key(d) < key(folder)
                    and (d / 'release.sha256').is_file()), key=key)
    if len(older) < 2:
        raise ValueError('Keep both prior release folders and checksums.')
    kits = []
    for d in older[-2:] + [folder]:
        kit = d / 'release/switchboard-server-kit.tar.gz'
        digest = hashlib.sha256()
        with kit.open('rb') as stream:
            for block in iter(lambda: stream.read(1024 * 1024), b''):
                digest.update(block)
        if (digest.hexdigest() + '  ' + kit.name not in (d / 'release.sha256').read_text(encoding='utf-8').splitlines()
                or kit_version(kit) != d.name):
            raise ValueError('Wrong or changed kit for ' + d.name)
        kits.append(kit)
    return kits


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('image')
    p.add_argument('--by-hand', type=Path)
    p.add_argument('--host', help='Stream directly to Docker on the Linux build host over SSH.')
    p.add_argument('kits', nargs='*', type=Path, metavar='KIT')
    args = p.parse_args()
    if args.by_hand:
        if args.kits:
            p.error('Use either three kits or --by-hand.')
        args.kits = by_hand(args.by_hand)
    if len(args.kits) != 3 or len({f.resolve() for f in args.kits}) != 3:
        p.error('Choose the two previous kits and the candidate.')
    versions = [tuple(map(int, kit_version(f).split('.'))) for f in args.kits]
    if not versions[0] < versions[1] < versions[2]:
        p.error('Supply distinct versions in increasing order.')
    command = container(args.image)
    if args.host:
        command = ['ssh', '-T', '-o', 'BatchMode=yes', '-o', 'ConnectTimeout=10', '--', args.host, shlex.join(command)]
    for previous in args.kits[:2]:
        with subprocess.Popen(command, stdin=subprocess.PIPE) as proc:
            with proc.stdin, tarfile.open(fileobj=proc.stdin, mode='w|', dereference=True) as stream:
                for path, name in [(previous, 'old'), (args.kits[2], 'new')]:
                    stream.add(path, arcname=name, recursive=False)
            if proc.wait():
                raise SystemExit('Release rehearsal failed.')


if __name__ == '__main__':
    inside() if sys.argv[1:] == ['inside'] else main()
