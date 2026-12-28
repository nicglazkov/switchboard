"""Rehearse two upgrades and restores inside disposable, offline Linux containers."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import urllib.request


def container(image):
    if not image or image.startswith('-'):
        raise ValueError('Choose a local image.')
    return ['docker', 'run', '--pull=never', '--rm', '-i', '--network=none', '--read-only',
            '--cap-drop=ALL', '--security-opt=no-new-privileges', '--user=10001:10001',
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


def verify(home, kit):
    app = home / '.local/share/switchboard/app'
    version = (kit / 'VERSION').read_text(encoding='utf-8').splitlines()[0]
    found = {}
    for part, path in [('server', 'server/server.py'), ('helper', 'agent/sb.py')]:
        if (app / path).read_bytes() == (kit / path).read_bytes():
            found[part] = (app / 'VERSION').read_text(encoding='utf-8').splitlines()[0]
    downloads = app.parent / 'downloads/node'
    if (downloads / 'sb.py').read_bytes() != (kit / 'agent/sb.py').read_bytes():
        found.pop('helper', None)
    node = Path.cwd() / 'check-node'
    shutil.copyfile(downloads / 'switchboard-node-linux', node)
    node.chmod(0o700)
    for name, path in [('hub', home / '.local/bin/switchboard-hub'), ('node', node)]:
        found[name] = run(path, '--version', capture_output=True, text=True).stdout.strip().split()[-1]
    check_versions(version, found)
    for route in ('8130/api/summary', '8132/healthz'):
        with urllib.request.urlopen('http://127.0.0.1:' + route, timeout=10) as response:
            if response.status != 200:
                raise ValueError('Health check failed for ' + route)
    result = run('python3', app / 'agent/sb.py', 'rpc', input='{"verb":"list"}', capture_output=True, text=True)
    if not json.loads(result.stdout).get('ok'):
        raise ValueError('The helper could not list chats.')


def check_uninstall(home):
    programs = ['.local/bin/switchboard' + suffix for suffix in ('', '-hub', '-node')]
    programs += ['.local/share/switchboard/' + name for name in
                 ('app', 'downloads', 'app.old', 'downloads.old', 'env', 'python', 'no-service')]
    left = [name for name in programs if os.path.lexists(home / name)]
    if left:
        raise ValueError('Still installed: ' + ', '.join(left))
    marker = home / '.config/switchboard/rehearsal.txt'
    if marker.read_text(encoding='utf-8') != 'before':
        raise ValueError('Uninstall changed a personal file.')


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
    versions = [(kit / 'VERSION').read_text(encoding='utf-8').splitlines()[0] for kit in (old, new)]
    if tuple(map(int, versions[0].split('.'))) >= tuple(map(int, versions[1].split('.'))):
        raise ValueError('Expected an upgrade.')
    ctl = home / '.local/bin/switchboard'
    saved = Path('saved')
    def install(kit):
        run('bash', kit / 'scripts/install/install-server.sh', '--yes', '--no-link', '--no-service', '--no-setup', '--plain')
        verify(home, kit)
    install(old)
    run(ctl, 'stop')
    marker = home / '.config/switchboard/rehearsal.txt'
    marker.parent.mkdir(exist_ok=True, parents=True)
    marker.write_text('before', encoding='utf-8')
    saved.mkdir()
    shutil.copytree(home, saved / 'home', symlinks=True)
    (saved / 'ready').touch()
    run(ctl, 'start')
    # A continuing writer stands in for a user's program. It must never restart.
    with open('progress', 'wb') as output, subprocess.Popen(['python3', '-u', '-c', 'import time\nwhile True: print(1); time.sleep(.25)'],
                          stdout=output) as worker:
        try:
            for action in ('update', 'restore'):
                size = Path('progress').stat().st_size
                if action == 'update':
                    install(new)
                    if marker.read_text(encoding='utf-8') != 'before':
                        raise ValueError('Update lost saved data.')
                    marker.write_text('after', encoding='utf-8')
                else:
                    run(ctl, 'stop')
                    restore(home, saved)
                    run(ctl, 'start')
                    verify(home, old)
                    if marker.read_text(encoding='utf-8') != 'before':
                        raise ValueError('Restore lost saved data.')
                if worker.poll() is not None or Path('progress').stat().st_size <= size:
                    raise ValueError('Background work stopped during ' + action)
        finally:
            worker.terminate()
    # Check the candidate, not the version we just rolled back to.
    install(new)
    run(ctl, 'uninstall', '--yes')
    check_uninstall(home)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('image')
    p.add_argument('kits', nargs=3, type=Path, metavar='KIT')
    args = p.parse_args()
    if len({f.resolve() for f in args.kits}) != 3:
        p.error('Choose the two previous kits and the candidate.')
    for previous in args.kits[:2]:
        with subprocess.Popen(container(args.image), stdin=subprocess.PIPE) as proc:
            with proc.stdin, tarfile.open(fileobj=proc.stdin, mode='w|', dereference=True) as stream:
                for path, name in [(previous, 'old'), (args.kits[2], 'new')]:
                    stream.add(path, arcname=name, recursive=False)
            if proc.wait():
                raise SystemExit('Release rehearsal failed.')


if __name__ == '__main__':
    inside() if sys.argv[1:] == ['inside'] else main()
