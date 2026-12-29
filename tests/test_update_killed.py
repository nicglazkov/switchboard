"""server/selfupdate.py after an installer that was killed at any step (#476). The real updater, install-server.sh and
`switchboard` command, in made-up home folders, with stand-ins for systemd, launchd and the release. They have a file of
their own because they take a while, and files run side by side."""
import concurrent.futures, json, os, shutil, signal, subprocess, sys, tarfile, time, unittest
from pathlib import Path
from tests import test_install_server as scripts  # the home folder and the PATH of stand-ins

ROOT = Path(__file__).resolve().parents[1]

# The updater as serverctl starts it, but for the release: that one is the file FAKE_KIT.
UPDATER = """import hashlib, os, shutil, sys
sys.path.insert(0, sys.argv.pop(1))
import selfupdate
sys.platform = sys.argv.pop(1)
sha = hashlib.sha256(open(os.environ['FAKE_KIT'], 'rb').read()).hexdigest()
selfupdate.signed_sha = lambda *a: sha
selfupdate.download = lambda url, to, st: shutil.copyfile(os.environ['FAKE_KIT'], to) and sha
class Full:  # a file on a disk that fills up once a part is stopped
    def __init__(self, f):
        self.f = f
    def write(self, b):
        if os.path.exists(os.environ['FAKE_RUN'] + '/full'):
            raise OSError(28, 'No space left on device')
        return self.f.write(b)
    def fileno(self):  # what `switchboard` writes to it fails too
        if os.path.exists(os.environ['FAKE_RUN'] + '/full') and os.path.exists('/dev/full'):
            return os.open('/dev/full', os.O_WRONLY)
        return self.f.fileno()
    def __enter__(self):
        return self
    def __exit__(self, *a):
        self.f.close()
    def __getattr__(self, name):
        return getattr(self.f, name)
if os.environ.get('FAKE_FULL'):
    selfupdate.open = lambda *a, **k: Full(open(*a, **k))
sys.argv += ['--version', '2.0.0', '--sha256', sha, '--repo', 'a/b', '--url', 'x', '--list', 'x', '--key', 'x']
selfupdate.main()
"""
# Each command that changes something counts as a step. At step KILL_AT the installer, which leads its process group, is
# killed at once. What it was running lives on, as it would.
STEP = """#!/bin/bash
n=""
case "$*" in  # looking changes nothing, and neither does a start that launchd refuses
  print*|"--user show"*) n=none ;;
  bootstrap*) ! grep -q leaving "$FAKE_RUN/$(basename "$3" .plist)" || n=none ;;
esac
[ -n "$n" ] || { read -r n 2>/dev/null < "$FAKE_RUN/step" || :; n=$((n + 1)); echo "$n" > "$FAKE_RUN/step"; }
if [ "$n" = "$KILL_AT" ]; then
  lead=$(ps -o pgid= -p $$ | tr -d ' ')
  case "$(ps -o args= -p "$lead")" in *install-server.sh*)
    echo "${0##*/} $*" > "$FAKE_RUN/killed"
    kill -9 "$lead"
    %s ;;
  esac
fi
now() { echo "up $(cat "$HOME/.local/share/switchboard/app/VERSION" 2>/dev/null)"; }
"""
STEP_FILE = STEP % 'exit 1' + '''case "${FAKE_FAIL:+$*}" in *"$FAKE_FAIL") [ -z "$FAKE_FAIL" ] || { echo "No space left on device" >&2; exit 1; } ;; esac
PATH=/usr/bin:/bin; exec "${0##*/}" "$@"
'''
STEP_SYSTEMCTL = STEP % ':' + """[ "$FAKE_MODE" = systemd ] || exit 1
f="$FAKE_RUN/${3:-}"
case "$2" in
  stop) echo down > "$f" ;;
  restart) [ -s "$FAKE_UNITS/$3.service" ] && now > "$f" ;;
  start) cp "$HOME/.local/share/switchboard/update/state.json" "$FAKE_RUN/seen"
         read -r is _ < "$f"; [ "$is" = up ] || { [ -s "$FAKE_UNITS/$3.service" ] && now > "$f"; } ;;
esac
exit 0
"""
# A stopped part takes 25 looks to go, more than `switchboard start` waits and less than `start --missing` does (as launchd's
# 20 seconds), and launchd refuses it until then.
STEP_LAUNCHCTL = STEP % ':' + """n=${3:-$2}; n=${n##*/}; [ "$1" = kickstart ] || n=${n%.plist}
f="$FAKE_RUN/$n"; read -r is left < "$f"
gone() {
  [ "$is" = leaving ] || return
  left=$((left - 1)); echo "leaving $left" > "$f"
  if [ "$left" = 0 ]; then is=down; echo down > "$f"; fi
}
case "$1" in
  print) gone; [ "$is" != down ] || exit 113
         printf 'gui/501/%s = {\\n\\tpath = %s\\n\\tstate = running\\n}\\n' "$n" "$FAKE_UNITS/$n.plist" ;;
  bootout) [ "$is" != down ] || exit 3
           [ -z "$FAKE_FULL" ] || : > "$FAKE_RUN/full"
           [ "$is" = leaving ] || echo "leaving 25" > "$f" ;;
  bootstrap) gone; [ "$is" = down ] && [ -s "$3" ] || { echo "Bootstrap failed: 5" >&2; exit 5; }
             now > "$f" ;;
  kickstart) [ "$is" = up ] || exit 3 ;;
esac
exit 0
"""
# Mock services advance one step per status call. Honor zero retry sleeps there.
STEP_SLEEP = """#!/bin/sh
case "$FAKE_MODE:$1" in launchd:0|systemd:0) exit 0 ;; esac
exec /bin/sleep 0.02
"""
WAITING_SERVER = """import os, time
open(os.path.join(os.environ['FAKE_RUN'], 'server'), 'w').write('up ' + VERSION)
while True:
    time.sleep(1)
"""


class KilledInstallerTest(scripts.Scripts):
    """The real updater, installer and `switchboard` command, with the installer killed at every step that changes
    something (#476). Afterwards the old version is back as a whole and every part runs on it."""
    MODES = {'systemd': ('linux', 'Linux', '.config/systemd/user', '.service', ['switchboard', 'switchboard-hub', 'switchboard-downloads']),
             'launchd': ('darwin', 'Darwin', 'Library/LaunchAgents', '.plist',
                         ['com.switchboard.server', 'com.switchboard.hub', 'com.switchboard.downloads']),
             'plain': ('linux', 'Linux', '.config/systemd/user', '.service', [])}
    WHAT = ('server/server.py', 'switchboard-hub', 'server/downloads.py')

    def setUp(self):
        super().setUp()
        self.shim('uname', scripts.UNAME % '"$FAKE_OS"')
        for name in ('mv', 'rm', 'cp', 'install'):
            self.shim(name, STEP_FILE)
        self.shim('systemctl', STEP_SYSTEMCTL)
        self.shim('launchctl', STEP_LAUNCHCTL)
        self.shim('sleep', STEP_SLEEP)
        self.old = self.kit('1.0.0', WAITING_SERVER).parents[2]
        new = self.kit('2.0.0', WAITING_SERVER).parents[2]
        (new / 'native' / 'dist').mkdir()
        for system in ('linux', 'mac'):
            hub = new / 'native' / 'dist' / f'switchboard-hub-{system}'
            hub.write_text(scripts.HUB % '2.0.0')
            hub.chmod(0o755)
        self.kit_file = self.tmp / 'kit.tar.gz'
        with tarfile.open(self.kit_file, 'w:gz') as t:
            t.add(new, 'kit')
        self.tool = self.tmp / 'updater.py'
        self.tool.write_text(UPDATER)
        (self.tmp / 'answer').write_text('ok')

    def parts(self, home):
        """{pid: (parent's pid, command line)} of the processes that run from this home folder."""
        out = subprocess.run(['ps', '-eo', 'pid=,ppid=,args='], capture_output=True, text=True).stdout
        return {int(pid): (int(parent), args) for pid, parent, args in (line.split(None, 2) for line in out.splitlines()
                                                                       if f'{home}/.local' in line)}

    def update(self, mode, answers, kill_at, full=''):  # full: 'full', or the end of the one command that finds no room
        """One update from 1.0.0 to 2.0.0. Returns (steps taken, what is wrong afterwards, the step it was
        killed at)."""
        platform, system, units, ext, names = self.MODES[mode]
        home = self.tmp / f'{mode}-{answers}-{kill_at}{full.replace(".", "-")}'
        share, run, units = home / '.local/share/switchboard', home / 'run', home / units
        for d in (share, run, units, home / '.local/bin', home / '.config/switchboard', share / 'update'):
            d.mkdir(parents=True, exist_ok=True)
        shutil.copytree(self.old, share / 'app')
        (home / '.config/switchboard/node.json').write_text('{}')  # linked already
        shutil.copy(scripts.INSTALL / 'switchboard', home / '.local/bin/switchboard')
        (home / '.local/bin/switchboard-hub').write_text(scripts.HUB % '1.0.0')
        (home / '.local/bin/switchboard-hub').chmod(0o755)
        for n in names:
            (units / f'{n}{ext}').write_text('old')
            (run / n).write_text('up 1.0.0 (abc1234)\n')
        check = self.tmp / 'answer' if answers else self.tmp / 'none'
        ports = {f'SWITCHBOARD_{p}': str(self.port) for p in ('PORT', 'HUB_PORT', 'DOWNLOADS_PORT')}
        env = dict(self.env, HOME=str(home), FAKE_OS=system, FAKE_MODE=mode, FAKE_RUN=str(run), FAKE_UNITS=str(units),
                   FAKE_KIT=str(self.kit_file), KILL_AT='0', FAKE_FULL=full if full == 'full' else '',
                   FAKE_FAIL='' if full == 'full' else full, SWITCHBOARD_INSTALL_CHECK_URL=check.as_uri(),
                   SWITCHBOARD_INSTALL_WAIT='1', SWITCHBOARD_SETTLE='26', SWITCHBOARD_RETRY_SLEEP='0', **ports)
        try:
            if mode == 'plain':
                subprocess.run(['bash', str(home / '.local/bin/switchboard'), 'start'], env=env, timeout=60,
                               stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            (run / 'step').write_text('0')
            (share / 'update' / 'state.json').write_text(json.dumps({'version': '2.0.0', 'from': '1.0.0', 'ok': None}))
            p = subprocess.run([sys.executable, str(self.tool), str(ROOT / 'server'), platform, '--dir', str(share / 'update')],
                               env=dict(env, KILL_AT=str(kill_at)), timeout=170, stdin=subprocess.DEVNULL, start_new_session=True,
                               stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
            steps, wrong = int((run / 'step').read_text()), []
            if p.returncode:
                wrong.append(p.stdout[-600:])
            version = share / 'app' / 'VERSION'
            here = version.read_text().strip() if version.is_file() else 'no app folder'
            if mode == 'plain':
                end = time.monotonic() + 10
                while True:
                    try:
                        said = [(run / 'server').read_text(encoding='utf-8')]
                    except OSError:
                        said = []
                    parts = self.parts(home)
                    lines = [line for parent, line in parts.values() if parent not in parts]
                    counts = [sum(w in line for line in lines) for w in self.WHAT]
                    if (counts == [1, 1, 1] and said == ['up ' + here.split()[0]]) or time.monotonic() >= end:
                        break
                    time.sleep(0.05)
                if counts != [1, 1, 1] or said != ['up ' + here.split()[0]]:
                    wrong.append(f'{counts} run, {said}, and the folder has {here}')
            else:
                said = [(run / n).read_text().strip() for n in names]
                if (kill_at or full) and said != [f'up {here}'] * 3:
                    wrong.append(f'{said}, and the folder has {here}')
            hub = subprocess.run([str(home / '.local/bin/switchboard-hub'), '--version'], capture_output=True, text=True).stdout
            if hub.split()[-1:] != here.split()[:1]:
                wrong.append(f'the folder has {here}, and the hub is {hub}')
            if [p for p in (share / 'update').iterdir() if p.name.startswith(('work', 'lock'))]:
                wrong.append('the kit or the lock is still there')
            state = json.loads((share / 'update' / 'state.json').read_text())
            # (with the disk still full the result can't be saved: it says "stopped part way" after a while)
            if state.get('ok') is not (None if full == 'full' else here.startswith('2.0.0')) or full and state['ok']:
                wrong.append(f'the folder has {here}, and the state is {state}')
            at = (run / 'killed').read_text().strip().replace(str(share), '') if (run / 'killed').is_file() else None
            return steps, wrong, at
        finally:
            for pid in self.parts(home):
                try:
                    os.kill(pid, signal.SIGKILL)
                except OSError:
                    pass

    def every_step(self, mode):
        # A server that doesn't answer goes through all of it: the swap, the stop, the start and putting the old one
        # back. One that answers differs only at the end.
        steps = self.update(mode, False, 0)[0]
        good = self.update(mode, True, 0)[0]
        cases = [(False, n) for n in range(1, steps + 1)] + [(True, n) for n in range(max(1, good - 8), good + 1)]
        with concurrent.futures.ThreadPoolExecutor(6) as pool:
            done = [(c, at, wrong) for c, (_, wrong, at) in zip(cases, pool.map(lambda c: self.update(mode, *c), cases)) if at]
        if mode == 'systemd':  # during the repair it doesn't say "failed" yet: "Try it again" would start a second one
            seen = [json.loads(p.read_text()) for p in self.tmp.glob('systemd-*/run/seen')]
            self.assertGreater(len(seen), 10)
            self.assertEqual([s for s in seen if s.get('ok') is not None], [])
        self.assertEqual([d for d in done if d[2]], [])
        killed = [at for _, at, _ in done]
        for step in ('mv /app /app.old', 'mv /app.new /app', 'mv /app /app.bad', 'mv /app.old /app',
                     'mv /downloads/node.new /downloads/node'):
            self.assertIn(step, killed)

    @unittest.skipIf(os.name == 'nt', 'needs bash')
    def test_a_disk_that_fills_up_after_the_stop_leaves_the_old_server_running(self):
        self.assertEqual(self.update('launchd', False, 0, 'full')[1], [])

    @unittest.skipIf(os.name == 'nt', 'needs bash')
    def test_a_copy_that_finds_no_room_ends_the_update(self):
        for what in ('/switchboard-hub.old.new', '/switchboard.new'):
            for answers in (False, True):
                with self.subTest(what, answers=answers):
                    self.assertEqual(self.update('systemd', answers, 0, what)[1], [])

    def test_with_systemd(self):
        self.every_step('systemd')

    def test_with_launchd_and_a_slow_stop(self):
        self.every_step('launchd')

    def test_with_background_processes(self):
        self.every_step('plain')


if __name__ == '__main__':
    unittest.main()
