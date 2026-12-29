"""install-server.sh stopped at any step by Ctrl-C (INT), TERM or a closed terminal window (HUP), which reach the whole
process group, as they do from a terminal (#538). Afterwards one complete version is there, its parts run, and the exit
code and the text are true. Made-up home folders and stand-ins for systemd and launchd, as in test_update_killed."""
import concurrent.futures, json, os, shutil, signal, subprocess, sys, time, unittest
from tests import test_install_server as scripts
from tests import test_update_killed as killed
from tests.helpers import free_port

# Starts the installer as a login over ssh or a terminal window does: the first program of a terminal of its own.
# (A program started in the background may have been told to ignore Ctrl-C, and a script can't change that.)
TERMINAL = """import fcntl, os, signal, sys, termios
for s in (signal.SIGINT, signal.SIGHUP, signal.SIGTERM):
    signal.signal(s, signal.SIG_DFL)
os.setsid()
fcntl.ioctl(0, termios.TIOCSCTTY, 0)
os.execvp(sys.argv[1], sys.argv[1:])
"""
# Each command that changes something counts as a step, and so does each look whether the server answers. At step STOP_AT
# everything that belongs to the terminal is stopped before the command has done anything: by the signal STOP_BY, or for
# HUP by the test, which closes the terminal when it sees the file. That goes on once more at step STOP_AT + STOP_MORE.
STEP = """#!/bin/bash
n=""
case "${0##*/} $*" in
  "launchctl print"*|"systemctl --user show"*) n=none ;;
  "launchctl bootstrap"*) ! grep -q leaving "$FAKE_RUN/$(basename "$3" .plist)" || n=none ;;
  "python3 "*urllib*) ;;
  "python3 "*) n=none ;;
esac
if [ -z "$n" ] && [ -n "$STOP_AT" ]; then
  read -r n 2>/dev/null < "$FAKE_RUN/step" || :; n=$((n + 1)); echo "$n" > "$FAKE_RUN/step"
  if [ "$n" = "$STOP_AT" ] || [ "$n" = "$((STOP_AT + STOP_MORE))" ]; then
    echo "${0##*/} $*" >> "$FAKE_RUN/stopped"
    if [ "$STOP_BY" = ONE ]; then kill -TERM "$(cat "$FAKE_RUN/pid")"  # the installer alone, as the app's Stop does
    elif [ "$STOP_BY" != HUP ]; then kill -"$STOP_BY" 0; /bin/sleep 5
    elif [ "$n" = "$STOP_AT" ]; then : > "$FAKE_RUN/close"; /bin/sleep 5
    else kill -HUP 0; /bin/sleep 5; fi
  fi
fi
now() { echo "up $(cat "$HOME/.local/share/switchboard/app/VERSION" 2>/dev/null)"; }
"""
# Each stand-in part notes which signals it was told to ignore when it started (no ps on a Mac can say that). For the hub
# and the downloads, which are shell scripts, a program that they start does: it is told to ignore the same ones.
IGNORES = """import os, signal, sys
said = [s for s in ("HUP", "INT", "TERM") if signal.getsignal(getattr(signal, "SIG" + s)) == signal.SIG_IGN]
open(sys.argv[1] if sys.argv[1:] else os.environ["FAKE_RUN"] + "/ignores-%d" % os.getpid(), "w").write("ignores " + " ".join(said))
"""
SAY = f"""'{sys.executable}' -c '{IGNORES}' "$FAKE_RUN/ignores-$$"; """
OLD, NEW, HALF = '1.0.0', '2.0.0', '1.5.0'


@unittest.skipIf(os.name == 'nt' or not shutil.which('bash'), 'needs bash')
class StoppedInstallTest(scripts.Installs):
    MODES, WHAT, parts = killed.KilledInstallerTest.MODES, killed.KilledInstallerTest.WHAT, killed.KilledInstallerTest.parts

    def setUp(self):
        super().setUp()
        self.shim('uname', scripts.UNAME % '"$FAKE_OS"')
        for name in ('mv', 'rm', 'cp', 'install'):
            self.shim(name, STEP + 'PATH=/usr/bin:/bin; exec "${0##*/}" "$@"\n')
        self.shim('python3', STEP + (scripts.PYTHON % sys.executable).split('\n', 1)[1].replace('while :;', SAY + 'while :;'))
        self.shim('systemctl', STEP + killed.STEP_SYSTEMCTL.split('VERSION" 2>/dev/null)"; }\n', 1)[1].replace(
            'cp "$HOME/.local/share/switchboard/update/state.json" "$FAKE_RUN/seen"', ':'))
        self.shim('launchctl', STEP + killed.STEP_LAUNCHCTL.split('VERSION" 2>/dev/null)"; }\n', 1)[1])
        self.shim('sleep', killed.STEP_SLEEP)
        self.kits = {v: self.kit(v, killed.WAITING_SERVER.replace('while True:', IGNORES + 'while True:')).parents[2] for v in (OLD, NEW, HALF)}
        for v, kit in self.kits.items():
            self.shim(f'hub-{v}', (scripts.HUB % v).replace('while :;', SAY + 'while :;'))
            (kit / 'scripts/install/setup.py').write_text('')  # (on a terminal it is asked for new settings at the end)
        (self.tmp / 'answer').write_text('ok')

    def ignored(self, home, within=10.0):
        """{command line: the signals it ignores} of the parts that run from this home folder, once each has said so."""
        end = time.monotonic() + within
        while True:
            parts = self.parts(home)
            files = {line: home / f'run/ignores-{pid}' for pid, (parent, line) in parts.items() if parent not in parts}
            said = {line: f.read_text() if f.exists() else '' for line, f in files.items()}
            if (len(files) == len(self.WHAT) and all(said.values())) or time.monotonic() > end:
                return said
            time.sleep(0.025)

    def stopped(self, mode, by, at, *, answers=False, half=False, more=0, fancy=False, args=()):
        """One install of 2.0.0 over 1.0.0, stopped at step `at`. half: an install of 1.5.0 was killed before it.
        Returns (steps, what is wrong afterwards, the commands it was stopped at)."""
        import pty  # not on Windows
        _, system, units, ext, names = self.MODES[mode]
        home = self.tmp / f'{mode}-{by}-{at}-{answers}-{half}-{more}-{fancy}-{len(args)}'
        share, run, units, bin = home / '.local/share/switchboard', home / 'run', home / units, home / '.local/bin'
        for d in (share, run, units, bin, home / '.config/switchboard'):
            d.mkdir(parents=True, exist_ok=True)
        shutil.copytree(self.kits[OLD], share / 'app')
        (home / '.config/switchboard/node.json').write_text('{}')  # linked already
        shutil.copy(scripts.INSTALL / 'switchboard', bin / 'switchboard')
        shutil.copy(self.fake / f'hub-{OLD}', bin / 'switchboard-hub')
        for n in names:
            (units / f'{n}{ext}').write_text('old')
            (run / n).write_text(f'up {HALF if half else OLD} (abc1234)\n')
        ports = {f'SWITCHBOARD_{p}': str(self.port) for p in ('PORT', 'HUB_PORT', 'DOWNLOADS_PORT')}
        env = dict(self.env, HOME=str(home), FAKE_OS=system, FAKE_MODE=mode, FAKE_RUN=str(run), FAKE_UNITS=str(units),
                   STOP_BY=by, STOP_MORE=str(more or 100000), SWITCHBOARD_INSTALL_CHECK_URL=(self.tmp / ('answer' if answers else 'none')).as_uri(),
                   SWITCHBOARD_INSTALL_WAIT='2', SWITCHBOARD_SETTLE='12', SWITCHBOARD_RETRY_SLEEP='0', **ports)
        master = p = None
        try:
            if mode == 'plain':
                subprocess.run(['bash', str(bin / 'switchboard'), 'start'], env=env, timeout=60, start_new_session=True,
                               stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            if half:
                (share / 'app').rename(share / 'app.old')
                shutil.copytree(self.kits[HALF], share / 'app')
                (bin / 'switchboard-hub').rename(bin / 'switchboard-hub.old')
                shutil.copy(self.fake / f'hub-{HALF}', bin / 'switchboard-hub')
            if fancy:
                env.pop('NO_COLOR')
                env['TERM'] = 'xterm'
            master, end = pty.openpty()
            p = subprocess.Popen([sys.executable, '-c', TERMINAL, 'bash', str(self.kits[NEW] / 'scripts/install/install-server.sh'), '--yes',
                                  '--no-setup', *([] if fancy else ['--plain']), '--hub-binary', str(self.fake / f'hub-{NEW}'), *args],
                                 stdin=end, stdout=end, stderr=end, env=dict(env, STOP_AT=str(at)), cwd=str(self.tmp))
            os.close(end)
            os.set_blocking(master, False)
            out, limit = b'', time.monotonic() + 120
            while True:
                done = p.poll() is not None
                if master is not None:
                    try:
                        got = os.read(master, 65536)
                        out += got
                        if got:  # (nothing on a Mac: the other end is gone)
                            continue
                    except OSError:  # nothing now, or the other end is gone
                        pass
                    if (run / 'close').exists():
                        os.close(master)  # what writes to it fails, and the shell that ran the installer passes HUP on
                        master = None
                        os.killpg(p.pid, signal.SIGHUP)
                if done:
                    break
                if time.monotonic() > limit:
                    return 0, ['it never ended'], []
                time.sleep(0.01)
            out, steps, wrong = out.decode(errors='replace'), int((run / 'step').read_text()), []
            at_ = (run / 'stopped').read_text().replace(str(share), '').splitlines() if (run / 'stopped').exists() else []
            # (HUP: the terminal is closed, so there is no text to look at)
            here = (share / 'app/VERSION').read_text().strip() if (share / 'app/VERSION').is_file() else 'no app folder'
            version = here.split()[0]
            code = 128 + getattr(signal, 'SIG' + by)
            # A server that doesn't answer has failed (1), also when it's stopped while the old one goes back.
            if at_ and p.returncode not in ((code,) if answers else (code, 1)) or not at_ and p.returncode != (0 if answers else 1):
                wrong.append(f'exit code {p.returncode}')
            if version != OLD and not (answers and version == NEW):
                wrong.append(f'the folder has {here}')
            if list((share / 'app').glob('app*')):
                wrong.append('a server inside the server')
            if at_ and by != 'HUP':
                said = ' '.join(out.split())
                back = 'was put back' in said
                if back > (version == OLD) or half and 'Putting the server in place' not in said and (not back or p.returncode != code) or ('new server is in place' in said) != (version == NEW):
                    wrong.append(f'the folder has {here}, and it said {said[-300:]}')
            hub = subprocess.run([str(bin / 'switchboard-hub'), '--version'], capture_output=True, text=True).stdout
            if hub.split()[-1:] != [version]:
                wrong.append(f'the folder has {here}, and the hub is {hub}')
            left = [x.name for d in (share, bin, units) for x in d.iterdir() if x.name.endswith(('.old', '.bad', '.gone'))]
            if left:
                wrong.append(f'{left} left')
            if mode == 'plain':
                said = self.ignored(home)
                ran, parts = (run / 'server').read_text(), self.parts(home)
                lines = [line for parent, line in parts.values() if parent not in parts]
                counts = [sum(w in line for line in lines) for w in self.WHAT]
                if counts != [1, 1, 1] or ran != f'up {version}':
                    wrong.append(f'{counts} run, {ran}, and the folder has {here}')
                # The last ones may have been started by an install that ignores all three. They ignore only HUP, as always
                # (nohup): a closed window doesn't end them, and INT and TERM do.
                if set(said.values()) != {'ignores HUP'}:
                    wrong.append(f'signals: {said}')
            else:
                ran = [(run / n).read_text().strip() for n in names]
                if ran != [f'up {here}'] * 3:
                    wrong.append(f'{ran}, and the folder has {here}')
            return steps, wrong, at_
        finally:
            if master is not None:
                os.close(master)
            if p is not None and p.poll() is None:
                p.kill()
                p.wait()
            for pid in self.parts(home):
                try:
                    os.kill(pid, signal.SIGKILL)
                except OSError:
                    pass

    def first(self, mode, at, after, more=0):
        """A first install of 2.0.0, stopped at step `at` as the app stops it: only the installer hears it, and there is no
        terminal. A stopped first install removes what it put there itself (#623). `after`: 'clean' checks nothing is left,
        'again' runs setup again after the stop. Returns (steps, what is wrong afterwards)."""
        _, system, units, ext, names = self.MODES[mode]
        home = self.tmp / f'first-{mode}-{at}-{after}-{more}'
        share, run, units, bin = home / '.local/share/switchboard', home / 'run', home / units, home / '.local/bin'
        cfg = home / '.config/switchboard'
        for d in (run, units, cfg):
            d.mkdir(parents=True)
        (cfg / 'node.json').write_text('{"hub": "https://other.example:8132"}')  # pre-existing link stays
        original = {'kept': True, 'origins': ['http://127.0.0.1:8130']}
        (cfg / 'server.json').write_text(json.dumps(original))
        (cfg / 'downloads.json').write_text('{"node":"http://127.0.0.1:8131/node"}')
        for n in names:
            (run / n).write_text('down\n')
        # (of its own: two installs that look at one port at the same moment take each other for a program that has it, on a Mac)
        ports = {f'SWITCHBOARD_{p}': str(free_port(lease=self.addCleanup)) for p in ('PORT', 'HUB_PORT', 'DOWNLOADS_PORT')}
        env = dict(self.env, HOME=str(home), FAKE_OS=system, FAKE_MODE=mode, FAKE_RUN=str(run), FAKE_UNITS=str(units),
                   STOP_BY='ONE', STOP_MORE=str(more or 100000), SWITCHBOARD_INSTALL_CHECK_URL=(self.tmp / 'answer').as_uri(),
                   SWITCHBOARD_INSTALL_WAIT='2', SWITCHBOARD_SETTLE='12', SWITCHBOARD_RETRY_SLEEP='0', **ports)

        def runs(*cmd, **more_env):
            # (to a file: a part that's left running must not hold a pipe open)
            with open(run / 'out', 'w+') as f:
                p = subprocess.run(cmd, stdin=subprocess.DEVNULL, stdout=f, stderr=f, env=dict(env, **more_env), cwd=str(self.tmp),
                                   timeout=120, start_new_session=True)
                f.seek(0)
                return p.returncode, f.read()

        def up(started=False):
            if mode == 'plain':
                if started:
                    self.ignored(home)
                else:
                    end = time.monotonic() + 10
                    while self.parts(home) and time.monotonic() < end:
                        time.sleep(0.05)
            return [line for _, line in self.parts(home).values()] + [n for n in names if (run / n).read_text().startswith('up')]
        install = ('bash', '-c', 'echo $$ > "$FAKE_RUN/pid"; exec bash "$@"', 'x', str(self.kits[NEW] / 'scripts/install/install-server.sh'),
                   '--yes', '--no-setup', '--plain', '--service', '--hub-binary', str(self.fake / f'hub-{NEW}'))
        try:
            code, out = runs(*install, STOP_AT=str(at))
            self.assertTrue((run / 'step').exists(), f'it ended before its first step: {code}: {out[-600:]}')
            steps = int((run / 'step').read_text())
            if not at:
                return steps, [] if code == 0 else [out]
            wrong = [] if code == 143 else [f'exit code {code}: {out[-300:]}']
            left = [str(p) for p in (
                share, *units.glob('*switchboard*'),
                *([p for p in bin.iterdir()] if bin.exists() else []),
                cfg / 'ports.json',
            ) if p.exists() or p.is_symlink()]
            running = up()
            if left or running:
                wrong.append(f'after stop: {left} left, {running} run, {out[-500:]}')
            if (cfg / 'node.json').read_text() != '{"hub": "https://other.example:8132"}' or json.loads((cfg / 'server.json').read_text()) != original:
                wrong.append('pre-existing config was changed or removed')
            if json.loads((cfg / 'downloads.json').read_text()) != {'node': 'http://127.0.0.1:8131/node'}:
                wrong.append('pre-existing downloads address was changed')
            if after == 'again':
                code, out = runs(*install, STOP_AT='')
                if code or (share / 'app/VERSION').read_text().split()[0] != NEW or len(up(started=True)) < 3:
                    wrong.append(f'again: {code}, {up()}, {out[-300:]}')
            return steps, wrong
        finally:
            for pid in self.parts(home):
                try:
                    os.kill(pid, signal.SIGKILL)
                except OSError:
                    pass

    def test_a_first_install_stopped_by_the_app(self):
        """A stopped first install removes what it put there itself, even if stopped again during removal (#623)."""
        shutil.copy(scripts.ROOT / 'server/leftovers.py', self.kits[NEW] / 'server/leftovers.py')
        for mode in self.MODES:
            with self.subTest(mode):
                steps, wrong = self.first(mode, 0, '')
                self.assertEqual(wrong, [])
                cases = [(n, 'clean', 2 if n % 5 == 0 else 0) for n in range(1, steps + 1)] + [
                    (n, 'again', 0) for n in range(1, steps + 1, 4)
                ]
                with concurrent.futures.ThreadPoolExecutor(6) as pool:
                    done = list(zip(cases, pool.map(lambda c: self.first(mode, *c)[1], cases)))
                self.assertEqual([d for d in done if d[1]], [])

    def test_stopped_first_install_keeps_non_ours_switchboard_and_reports_unremovable(self):
        """A pre-existing non-Switchboard file at ~/.local/bin/switchboard stays; unremovable files are named (#623)."""
        _, system, units_rel, _, names = self.MODES['plain']
        # 1. Non-Switchboard ~/.local/bin/switchboard stays untouched after a stop past s_server.
        home = self.tmp / 'first-foreign-sb'
        share, run, units, bin = home / '.local/share/switchboard', home / 'run', home / units_rel, home / '.local/bin'
        cfg = home / '.config/switchboard'
        for d in (run, units, bin, cfg):
            d.mkdir(parents=True)
        (cfg / 'node.json').write_text('{}')
        foreign = bin / 'switchboard'
        foreign.write_text('#!/bin/sh\necho my-own-tool\n')
        foreign.chmod(0o755)
        for n in names:
            (run / n).write_text('down\n')
        ports = {f'SWITCHBOARD_{p}': str(free_port(lease=self.addCleanup)) for p in ('PORT', 'HUB_PORT', 'DOWNLOADS_PORT')}
        env = dict(self.env, HOME=str(home), FAKE_OS=system, FAKE_MODE='plain', FAKE_RUN=str(run), FAKE_UNITS=str(units),
                   STOP_BY='ONE', STOP_MORE='100000', SWITCHBOARD_INSTALL_CHECK_URL=(self.tmp / 'answer').as_uri(),
                   SWITCHBOARD_INSTALL_WAIT='2', SWITCHBOARD_SETTLE='12', SWITCHBOARD_RETRY_SLEEP='0', **ports)
        cmd = ('bash', '-c', 'echo $$ > "$FAKE_RUN/pid"; exec bash "$@"', 'x',
               str(self.kits[NEW] / 'scripts/install/install-server.sh'),
               '--yes', '--no-setup', '--plain', '--hub-binary', str(self.fake / f'hub-{NEW}'))
        p = subprocess.run(cmd, stdin=subprocess.DEVNULL, capture_output=True, text=True,
                           env=dict(env, STOP_AT='10'), cwd=str(self.tmp), timeout=120, start_new_session=True)
        self.assertEqual(p.returncode, 143, p.stdout + p.stderr)
        self.assertEqual(foreign.read_text(), '#!/bin/sh\necho my-own-tool\n')
        self.assertFalse((bin / 'switchboard.before').exists())
        self.assertFalse(share.exists())

        # 2. If something cannot be removed, it names what is left and how to remove it.
        home2 = self.tmp / 'first-unremovable'
        share2, run2, units2, bin2 = home2 / '.local/share/switchboard', home2 / 'run', home2 / units_rel, home2 / '.local/bin'
        cfg2 = home2 / '.config/switchboard'
        for d in (run2, units2, cfg2):
            d.mkdir(parents=True)
        (cfg2 / 'node.json').write_text('{}')
        for n in names:
            (run2 / n).write_text('down\n')
        # A shim for rm that refuses to delete switchboard-hub, simulating an unremovable file.
        deny_bin = self.tmp / 'deny-rm'
        deny_bin.mkdir()
        deny_rm = deny_bin / 'rm'
        deny_rm.write_text('#!/bin/sh\nfor a in "$@"; do case "$a" in *switchboard-hub) exit 1 ;; esac; done\nPATH=/usr/bin:/bin; exec rm "$@"\n')
        deny_rm.chmod(0o755)
        env2 = dict(env, HOME=str(home2), FAKE_RUN=str(run2), FAKE_UNITS=str(units2),
                    PATH=f'{deny_bin}:{self.env["PATH"]}')
        try:
            # Stop right after s_hub installs switchboard-hub (step ~14) so undo_first_install tries to remove it.
            p2 = subprocess.run(cmd, stdin=subprocess.DEVNULL, capture_output=True, text=True,
                                env=dict(env2, STOP_AT='16'), cwd=str(self.tmp), timeout=120, start_new_session=True)
            out2 = p2.stdout + p2.stderr
            self.assertEqual(p2.returncode, 143, out2)
            self.assertTrue((bin2 / 'switchboard-hub').exists(), out2)
            self.assertIn('Some files could not be removed:', out2)
            self.assertIn('switchboard-hub', out2)
            self.assertIn('Remove them yourself', out2)
        finally:
            for pid in self.parts(home2):
                try:
                    os.kill(pid, signal.SIGKILL)
                except OSError:
                    pass

    def cases(self, steps):
        """Each step with one of the signals in turn, or with all of them (it takes ten minutes)."""
        return [(by, n) for n in steps for i, by in enumerate(('INT', 'HUP', 'TERM')) if os.environ.get('SB_TEST_EVERY_SIGNAL') or n % 3 == i]

    def every_step(self, mode, last=None, **how):
        steps, wrong, _ = self.stopped(mode, 'TERM', 0, **how)
        self.assertEqual(wrong, [])
        first = 1
        if how.get('answers') and not how.get('half'):  # it differs from one that fails only at the end
            first = max(1, steps - 12)
        cases = self.cases(range(first, min(steps, last or steps) + 1))
        with concurrent.futures.ThreadPoolExecutor(6) as pool:
            done = [(c, at, wrong) for c, (_, wrong, at) in zip(cases, pool.map(lambda c: self.stopped(mode, *c, **how), cases))]
        self.assertEqual([d for d in done if d[2]], [])
        return [a for _, at, _ in done for a in at]

    def swapped(self, at):
        for step in ('mv /app /app.old', 'mv /app.new /app', 'mv /app /app.bad', 'mv /app.old /app'):
            self.assertIn(step, at)

    def test_with_systemd(self):
        self.swapped(self.every_step('systemd'))

    def test_with_launchd(self):
        self.swapped(self.every_step('launchd'))

    def test_with_background_processes(self):
        self.swapped(self.every_step('plain'))

    def test_a_server_that_answers(self):
        for mode in self.MODES:
            with self.subTest(mode):
                self.assertIn('mv /app.old /app.gone', self.every_step(mode, answers=True))

    def test_on_a_terminal_with_colors(self):
        self.swapped(self.every_step('systemd', fancy=True))

    def test_stopped_again_while_the_old_server_goes_back(self):
        steps = self.stopped('systemd', 'TERM', 0)[0]
        cases = [(by, steps // 2, m) for by, m in self.cases(range(1, steps // 2 + 1))]
        with concurrent.futures.ThreadPoolExecutor(6) as pool:
            done = list(zip(cases, pool.map(lambda c: self.stopped('systemd', c[0], c[1], more=c[2]), cases)))
        self.assertEqual([(c, at, wrong) for c, (_, wrong, at) in done if wrong], [])
        self.assertIn('mv /app.old /app', [at[1] for _, (_, _, at) in done if len(at) > 1])

    def test_after_a_killed_install(self):
        """The old server goes back first. Stopped then, the install doesn't go on."""
        for mode in self.MODES:
            with self.subTest(mode):
                self.assertIn('mv /app.old /app', self.every_step(mode, last=30, half=True, answers=True))


if __name__ == '__main__':
    unittest.main()
