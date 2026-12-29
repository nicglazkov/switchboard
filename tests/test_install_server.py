"""scripts/install, run for real in a throwaway home folder: install-server.sh over a server that is already there
(an update that does not start puts the old one back), the `switchboard` command's pid files and LaunchAgent
loading, the service files it writes for odd folder names, and the checksum checks of install-agent.sh and
get-server.sh. Nothing outside the temporary folder is touched: launchctl, systemctl, uname and curl are stand-ins
first on PATH, and the stand-in server listens on a free port of its own."""
import hashlib, html, http.server, json, os, plistlib, re, shutil, signal, socket, subprocess, sys, tempfile, threading, time
import unittest, urllib.request
from pathlib import Path
from tests import no_tasks, temproot
from tests.helpers import free_port

ROOT = Path(__file__).resolve().parents[1]
INSTALL = ROOT / 'scripts' / 'install'

GOOD_SERVER = '''import http.server, os, socket, runpy, threading
alive = runpy.run_path(%r)['_pid_alive']
owner = %d
def watch_owner():
    while alive(owner):
        threading.Event().wait(1)
    os._exit(0)
threading.Thread(target=watch_owner, daemon=True).start()
socket.getfqdn = lambda *a: ""  # (http.server looks up a name before it listens, which can take long)
class H(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        body = VERSION.encode()
        if self.path == '/api/summary':
            body = b'{"sessions": 0, "running": 0, "cold": 0, "online": 0, "machines": 0}'
        self.send_response(200)
        self.send_header('Content-Length', str(len(body)))
        self.end_headers()
        self.wfile.write(body)
    def log_message(self, *a):
        pass
http.server.HTTPServer(('127.0.0.1', int(os.environ['SB_TEST_PORT'])), H).serve_forever()
''' % (str(ROOT / 'agent' / 'sb.py'), os.getpid())
BAD_SERVER = 'import sys\nsys.exit(3)\n'

# python3 as the scripts find it. The downloads part (server/downloads.py, or python3 -m http.server 8131 before
# it) only waits here, so no test opens that port.
PYTHON = '''#!/bin/bash
case " $* " in *" -c "*) ;; *" -m http.server "*|*"/server/downloads.py "*) while :; do /bin/sleep 1; done ;; esac
exec "%s" "$@"
'''
HUB = '''#!/bin/sh
[ "$1" = --version ] && { echo "switchboard-hub %s"; exit 0; }
while :; do /bin/sleep 1; done
'''
UNAME = '''#!/bin/sh
case "$1" in -s|"") echo %s ;; *) exec /usr/bin/uname "$@" ;; esac
'''
LAUNCHCTL = '''#!/bin/sh
echo "$*" >> "$FAKE_LOG"
case "$1" in
  bootstrap)
    n=$(cat "$FAKE_LOG.n" 2>/dev/null || echo 0); n=$((n + 1)); echo "$n" > "$FAKE_LOG.n"
    [ "$n" -gt "${FAKE_REFUSE:-0}" ] && exit 0
    echo "Bootstrap failed: 5: Input/output error" >&2; exit 5 ;;
  kickstart) exit "${FAKE_KICK:-0}" ;;
esac
exit 0
'''
LOGGED = '''#!/bin/sh
echo "$*" >> "$FAKE_LOG"
exit 0
'''
# What stands in for every program that changes this computer (tests/no_tasks.py) until a test puts its own there. No
# systemd for this user, as in a container: what a test sees must not hang on the computer it runs on.
SERVICE = '''#!/bin/sh
echo "$(basename "$0") $*" >> "%s"
case "$(basename "$0") $*" in "systemctl --user show-environment") exit 1 ;; esac
exit 0
'''
# systemctl that keeps track of what starts with the computer, as links, and mv. $STOP_AT and $FAIL_AT are patterns for what
# they are asked: the script that asked is stopped right after it, or told that it failed.
SYSTEMCTL = '''#!/bin/sh
echo "$*" >> "$FAKE_LOG"
u="$HOME/.config/systemd/user"
for n; do case "$n" in switchboard*)
  case "$*" in
    *" enable "*) [ -f "$u/$n.service" ] && mkdir -p "$u/default.target.wants" && ln -sf "$u/$n.service" "$u/default.target.wants/$n.service" || exit 1 ;;
    *" disable "*) rm -f "$u/default.target.wants/$n.service" ;;
  esac ;; esac; done
case "$*" in ${STOP_AT:-none}) kill -TERM $PPID ;; esac
exit 0
'''
MV = '''#!/bin/sh
case "$*" in ${FAIL_AT:-none}) exit 1 ;; esac
/bin/mv "$@" || exit 1
case "$*" in ${STOP_AT:-none}) kill -TERM $PPID ;; esac
'''
# curl as install-agent.sh calls it (curl -fsSL URL -o FILE): the "server" is a folder.
CURL = '''#!/bin/sh
cp "$FAKE_DL/$(basename "$2")" "$4" 2>/dev/null
'''


@unittest.skipIf(os.name == 'nt' or not shutil.which('bash'), 'needs bash')
class Scripts(unittest.TestCase):
    """A home folder, a PATH of stand-ins, and the way to run a script in them."""
    FOLDER = 'box'

    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix='sb-install-')).resolve() / self.FOLDER
        ports = [free_port(lease=self.addCleanup) for _ in range(4)]
        self.addCleanup(self.cleanup)  # stop children before releasing the port leases
        self.home = self.tmp / 'home'
        self.fake = self.tmp / 'bin'
        self.home.mkdir(parents=True)
        self.fake.mkdir()
        self.shim('python3', PYTHON % sys.executable)
        self.services = self.tmp / 'services.log'
        for t in no_tasks.TOOLS:
            self.shim(t, SERVICE % self.services)
        for real, rc in (('security', 44), ('secret-tool', 1), ('loginctl', 1)):  # (nothing is kept there)
            self.shim(real, SERVICE.replace('\nexit 0', f'\nexit {rc}') % self.services)
        self.port = ports[0]
        self.url = f'http://127.0.0.1:{self.port}/'
        self.share = self.home / '.local' / 'share' / 'switchboard'
        self.bin = self.home / '.local' / 'bin'
        self.env = dict(HOME=str(self.home), PATH=f'{self.fake}:/usr/bin:/bin:/usr/sbin:/sbin', TZ='UTC', NO_COLOR='1',
                        LANG='C', DBUS_SESSION_BUS_ADDRESS='unix:path=/nowhere', SWITCHBOARD_CGROUP='/dev/null', SWITCHBOARD_APPLICATIONS=str(self.tmp / 'Applications'), SB_TEST_PORT=str(self.port), SWITCHBOARD_INSTALL_CHECK_URL=self.url,
                        SWITCHBOARD_PORT=str(self.port), SWITCHBOARD_DOWNLOADS_PORT=str(ports[1]), SWITCHBOARD_HUB_PORT=str(ports[2]),
                        SWITCHBOARD_RETRY_SLEEP='0.01', FAKE_LOG=str(self.tmp / 'calls.log'),
                        # no test reaches a hub that really runs on this computer: nothing listens on this port
                        SWITCHBOARD_HUB_URL=f'http://127.0.0.1:{ports[3]}', SWITCHBOARD_HUB_WAIT='1',
                        **{k: v for k, v in ((temproot.MARK, os.environ.get(temproot.MARK)), (temproot.BOX, str(self.tmp.parent))) if v})

    def cleanup(self):
        """Also what no pid file names: a script that was cut short can go on, and start the server after this."""
        temproot.stop(os.environ.get(temproot.MARK), str(self.tmp.parent))
        for f in (self.share / 'run').glob('*.pid') if not sys.platform.startswith('linux') and (self.share / 'run').is_dir() else []:
            try:
                os.kill(int(f.read_text().strip()), signal.SIGKILL)
            except (OSError, ValueError):
                pass
        shutil.rmtree(self.tmp.parent, ignore_errors=True)

    def shim(self, name, text):
        p = self.fake / name
        p.write_text(text)
        p.chmod(0o755)
        return p

    def run_script(self, script, *args, **env):
        """(exit code, what it printed). Output goes through a file: a part left running must not hold a pipe open."""
        out = self.tmp / 'out.txt'
        with open(out, 'w') as f:
            p = subprocess.run(['bash', str(script), *args], stdin=subprocess.DEVNULL, stdout=f,
                               stderr=subprocess.STDOUT, env=dict(self.env, **env), cwd=str(self.tmp), timeout=180)
        said = out.read_text(errors='replace')
        if p.returncode and env.get('SWITCHBOARD_INSTALL_WAIT') == '20' and (
                'did not start' in said or 'in use' in said or 'already taken' in said):
            try:
                said += self.why()
            except Exception as e:  # what the installer said is never lost to this
                said += f'(why: {e!r})'
        return p.returncode, said

    def why(self):
        """A good server that didn't start: it failed twice in whole runs and never alone, so it says what it can."""
        def ask(*cmd):
            try:
                return subprocess.run(cmd, capture_output=True, text=True, timeout=20).stdout
            except (OSError, subprocess.TimeoutExpired) as e:
                return f'{e}\n'
        try:
            now = self.answer(within=3)
        except Exception as e:  # another program has the port, and it doesn't speak HTTP
            now = repr(e)
        sockets = ask('ss', '-Htanp') if sys.platform.startswith('linux') else ask('lsof', '-nP', f'-iTCP:{self.port}')
        logs = {f.name: f.read_text(errors='replace')[-700:] for f in self.home.rglob('server.log')}
        pids = {f.name: f.read_text().strip() for f in self.share.glob('run/*.pid')}
        return (f'\n--- port {self.port}, load {os.getloadavg()}, answers now: {now}, pids: {pids}\n'
                + ''.join(' '.join(x.split()) + '\n' for x in sorted((x for x in sockets.splitlines() if f':{self.port} ' in x), key=lambda x: 'LISTEN' not in x)[:6])
                + ''.join(ask('ps', '-o', 'pid,ppid,etime,stat,args', '-p', p) for p in pids.values() if p) + f'--- logs: {logs}\n')

    def answer(self, within=10.0):
        """What the stand-in server says (its version), or None when nothing answers in time."""
        end = time.monotonic() + within
        while True:
            try:
                with urllib.request.urlopen(self.url, timeout=2) as r:
                    return r.read().decode()
            except OSError:
                if time.monotonic() > end:
                    return None
                time.sleep(0.025)

    def kit(self, version, server=GOOD_SERVER):
        d = self.tmp / f'kit-{version}'
        for sub in ('server', 'agent', 'scripts/install', 'native/crates/sb-core/src/term'):
            (d / sub).mkdir(parents=True)
        (d / 'server' / 'server.py').write_text(f'VERSION = {version!r}\n' + server)
        for f in ('ports.py', 'durable.py'):
            shutil.copy(ROOT / 'server' / f, d / 'server' / f)
        (d / 'agent' / 'sb.py').write_text('# the agent\n')
        (d / 'native/crates/sb-core/src/term/schemes.json').write_text('{}')
        (d / 'VERSION').write_text(f'{version} (abc1234)\n')
        for f in ('install-server.sh', 'switchboard', 'setup.py', 'install-agent.sh', 'install-agent.ps1'):
            shutil.copy(INSTALL / f, d / 'scripts' / 'install' / f)
        return d / 'scripts' / 'install' / 'install-server.sh'

    def installed_version(self):
        return (self.share / 'app' / 'VERSION').read_text().split()[0]


class StartupWait(unittest.TestCase):
    def test_only_a_summary_counts_as_installed(self):
        from unittest import mock
        import io
        script = (INSTALL / 'install-server.sh').read_text(encoding='utf-8')
        probe = script.split("answers() {", 1)[1].split(" -c '", 1)[1].split("\n'", 1)[0]
        data = dict(sessions=0, running=0, cold=0, online=0, machines=0)
        with mock.patch.object(sys, 'argv', ['probe', 'http://localhost/api/summary']), \
                mock.patch.object(urllib.request, 'build_opener') as opener:
            for body in ({}, {'sessions': 1}, data):
                opener.return_value.open.return_value = io.BytesIO(json.dumps(body).encode())
                if body == data:
                    exec(probe, {})
                else:
                    with self.assertRaises(SystemExit):
                        exec(probe, {})


    def test_last_interval_counts_before_rollback(self):
        # Exercise the installer's actual wait with a fake clock and no listener.
        from tests.helpers import run_installer_bash
        script = (INSTALL / 'install-server.sh').read_text(encoding='utf-8')
        start = script.index('wait_for_answer() {')
        wait = script[start:script.index('\n}', start) + 2]
        result = run_installer_bash(wait + '''
ANSWER_WAIT=3
calls=0
answers() { SECONDS=$((SECONDS + 2)); calls=$((calls + 1)); return 1; }
sleep() { :; }
wait_for_answer
echo "$? $calls"
''', text=True, capture_output=True)
        result.check_returncode()
        self.assertEqual(result.stdout.strip(), '1 2', result.stderr)
        for ready, code, elapsed in [(0, 0, 0), (1, 0, 1), (2, 1, 1)]:
            result = run_installer_bash(wait + '''
ANSWER_WAIT=1
now=0
answers() { [ "$now" -ge "$ready" ]; }
sleep() { now=$((now + $1)); }
wait_for_answer
echo "$? $now"
''', env=dict(os.environ, ready=str(ready)), text=True, capture_output=True)
            result.check_returncode()
            self.assertEqual(result.stdout.strip(), f'{code} {elapsed}', result.stderr)


class PortLease(unittest.TestCase):
    def test_installer_keeps_its_port_across_other_allocations(self):
        port = free_port(lease=self.addCleanup)
        for _ in range(45):
            self.assertNotEqual(free_port(), port)
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as other:
            with self.assertRaises(OSError):
                other.bind(('127.0.0.1', port))


class Installs(Scripts):
    def setUp(self):
        super().setUp()
        # Speed up the installer's answer retries and the command's status pause.
        # Leave signal timing, stop checks and the stand-in services' loops alone.
        self.shim('sleep', """#!/bin/sh
case "$1" in
  1|2) exec /bin/sleep 0.15 ;;
  *) exec /bin/sleep "$@" ;;
esac
""")

    def started(self, calls):
        """The calls, with how the node was started read as one word. A Linux computer whose user has no systemd
        of their own (a test run over ssh, a container) starts it as a background process, `run`, where a Mac
        and a Linux desktop register it, `install`. Both are a start; which one is the computer's, not the test's."""
        return ['install' if c == 'run' and sys.platform.startswith('linux') else c for c in calls]

    def install(self, version, *args, server=GOOD_SERVER, wait=20):
        return self.run_script(self.kit(version, server), '--yes', '--no-setup', '--plain', '--no-service', *args,
                               SWITCHBOARD_INSTALL_WAIT=str(wait))

    def hub(self, name):
        return str(self.shim(f'hub-{name}', HUB % name))

    def hub_here(self):
        return subprocess.run([str(self.bin / 'switchboard-hub'), '--version'], capture_output=True, text=True).stdout.strip()

    def leftovers(self):
        return sorted(p.name for p in list(self.share.iterdir()) + list(self.bin.iterdir())
                      if p.name.endswith(('.old', '.new', '.bad')))


# A hub that ends the installer that asks for its version, as a computer that loses power does.
KILLS = """#!/bin/sh
kill -9 $PPID
"""
# mv that stops everything the installer runs, once, when the old server is about to go back: Ctrl-C at that moment. (TERM,
# because a program started in the background may ignore Ctrl-C. The installer treats both the same.)
STOPS = """#!/bin/sh
case "$*" in */app.old\\ */app) [ -e "$FAKE_LOG.once" ] || { : > "$FAKE_LOG.once"; kill -TERM 0; sleep 5; } ;; esac
exec /bin/mv "$@"
"""


class OneAtATime(Installs):
    """Two installs at once, and one that is stopped by hand or killed (#538)."""
    BUSY = 'An update is already running on this computer. If it never ends, restart the home computer.'

    def hold(self):
        import fcntl
        self.share.mkdir(parents=True, exist_ok=True)
        f = open(self.share / 'install.lock', 'a')
        self.addCleanup(f.close)
        fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB)
        return f

    def test_installer_does_not_launch_an_older_desktop(self):
        tool = self.shim('receipt', '#!/bin/sh\ntouch "$HOME/launched"\n')
        code, out = self.run_script(self.kit('1.0.0'), '--yes', '--no-setup', '--plain', '--no-service', '--no-hub',
                                    SB_DESKTOP_RECEIPT=str(tool), SWITCHBOARD_INSTALL_WAIT='20')
        self.assertEqual(code, 0, out)
        self.assertFalse((self.home / 'launched').exists())

    def test_failed_receipt_does_not_fail_install_or_publish_partial_output(self):
        tool = self.shim('receipt', """#!/bin/sh
case "$1" in
  --setup-check) echo SB_FIRST_HOME ;;
  --setup-receipt) touch "$HOME/sealing"; echo 'SB_RECEIPT []'; exit 1 ;;
esac
""")
        code, out = self.run_script(self.kit('1.0.0'), '--yes', '--no-setup', '--plain', '--no-service', '--no-hub',
                                    SB_DESKTOP_RECEIPT=str(tool), SB_DESKTOP_RECEIPT_VERSION='4', SWITCHBOARD_INSTALL_WAIT='20')
        self.assertEqual(code, 0, out)
        self.assertTrue((self.home / 'sealing').exists(), out)
        self.assertNotIn('SB_RECEIPT', out)

    def test_two_installers_cannot_share_first_home_or_seal_each_others_receipt(self):
        tool = self.shim('receipt', """#!/bin/sh
touch "$HOME/$1"
while [ ! -f "$HOME/$1.go" ]; do sleep 0.05; done
case "$1" in
  --setup-check) echo SB_FIRST_HOME ;;
  --setup-receipt) echo SB_RECEIPT-sealed ;;
esac
""")
        args = ['--yes', '--no-setup', '--plain', '--no-service', '--no-hub']
        first, other = self.kit('1.0.0'), self.kit('2.0.0')
        out = self.tmp / 'first.log'
        with out.open('w') as log:
            child = subprocess.Popen(['bash', str(first), *args], env=dict(self.env, SB_DESKTOP_RECEIPT=str(tool), SB_DESKTOP_RECEIPT_VERSION='4',
                                     SWITCHBOARD_INSTALL_WAIT='20'), cwd=self.tmp, stdin=subprocess.DEVNULL,
                                     stdout=log, stderr=subprocess.STDOUT)
            try:
                for phase in ('--setup-check', '--setup-receipt'):
                    for _ in range(1200):
                        if (self.home / phase).exists() or child.poll() is not None:
                            break
                        time.sleep(0.05)
                    self.assertTrue((self.home / phase).exists(), out.read_text())
                    code, said = self.run_script(other, *args)
                    self.assertNotEqual(code, 0, said)
                    self.assertIn(self.BUSY, said)
                    (self.home / (phase + '.go')).touch()
                self.assertEqual(child.wait(timeout=30), 0, out.read_text())
            finally:
                for phase in ('--setup-check', '--setup-receipt'):
                    (self.home / (phase + '.go')).touch()
                if child.poll() is None:
                    child.kill()
                    child.wait()
        self.assertIn('SB_RECEIPT-sealed', out.read_text())
        self.assertEqual(self.installed_version(), '1.0.0')
        self.hold().close()

    def test_signal_while_taking_lock_does_not_undo_another_install(self):
        self.share.mkdir(parents=True)
        staging = self.share / 'app.new'
        staging.mkdir()
        self.shim('flock', '#!/bin/sh\nkill -TERM "$INSTALL_PID"\nexit 1\n')
        script = self.kit('1.2.3')
        boot = self.shim('launcher', '#!/bin/bash\nexport INSTALL_PID=$$\nexec bash "$@"\n')
        code, out = self.run_script(boot, str(script), '--yes', '--no-hub', '--plain')
        self.assertNotEqual(code, 0, out)
        self.assertTrue(staging.exists())

    def test_a_second_install_changes_nothing_while_one_runs(self):
        self.assertEqual(self.install('1.0.0', '--no-hub')[0], 0)
        lock = self.hold()  # (the server that install started doesn't hold it)
        (self.share / 'app.old').mkdir()  # the running install's
        code, out = self.install('2.0.0', '--no-hub')
        self.assertEqual(code, 1, out)
        self.assertIn(self.BUSY, out)
        self.assertEqual(self.installed_version(), '1.0.0')
        self.assertTrue((self.share / 'app.old').is_dir())
        (self.share / 'app.old').rmdir()
        lock.close()
        code, out = self.install('3.0.0', '--no-hub')
        self.assertEqual(code, 0, out)
        self.assertEqual(self.answer(), '3.0.0')

    def only_perl(self, first=''):
        """A PATH without the flock command, as on a Mac. `first` is Perl that runs before the installer's."""
        d = self.tmp / 'no-flock'
        d.mkdir()
        for p in [p for at in ('/usr/bin', '/bin') for p in Path(at).iterdir() if p.name not in ('flock', 'perl')]:
            if not (d / p.name).is_symlink():
                (d / p.name).symlink_to(p)
        (d / 'perl').write_text(f"#!/bin/sh\nexec {shutil.which('perl')} -e '{first};' \"$@\"\n")
        (d / 'perl').chmod(0o755)
        self.env['PATH'] = f'{self.fake}:{d}'

    @unittest.skipUnless(shutil.which('perl'), 'needs Perl')
    def test_perl_says_somebody_has_it_only_when_somebody_has(self):
        lock = self.hold()
        self.only_perl()
        code, out = self.install('1.0.0', '--no-hub')
        self.assertEqual((code, self.BUSY in out), (1, True), out)
        lock.close()

    def test_first_install_lock_is_unlinked_while_held_and_never_by_a_loser(self):
        """A losing concurrent first install never removes the active lock file, and a holder removes it before freeing fd 9."""
        import fcntl, threading
        # 1. Two first installs both observe LOCK_WAS=0 before one_at_a_time: the loser must not unlink the winner's lock.
        ready, taken = self.tmp / 'ready', self.tmp / 'taken'
        self.shim('uname', f"""#!/bin/sh
if [ ! -f "{taken}" ]; then
  : > "{ready}"
  while [ ! -f "{taken}" ]; do sleep 0.02; done
fi
exec /usr/bin/uname "$@"
""")
        held = {}

        def take_lock():
            end = time.monotonic() + 30
            while not ready.exists() and time.monotonic() < end:
                time.sleep(0.01)
            held['f'] = self.hold()
            taken.write_text('1')

        t = threading.Thread(target=take_lock, daemon=True)
        t.start()
        code, out = self.install('1.0.0', '--no-hub')
        t.join(5)
        self.assertEqual((code, self.BUSY in out), (1, True), out)
        lock_file = self.share / 'install.lock'
        self.assertTrue(lock_file.exists(), 'loser must not remove the winner lock file')
        self.assertEqual(os.stat(lock_file).st_ino, os.fstat(held['f'].fileno()).st_ino)
        held['f'].close()
        lock_file.unlink()
        self.share.rmdir()
        (self.fake / 'uname').unlink()

        # 2. A refused first install that holds the lock removes install.lock BEFORE releasing fd 9.
        probe = self.tmp / 'lock-state'
        self.shim('rm', f"""#!/bin/sh
for a in "$@"; do
  case "$a" in
    */install.lock)
      "{sys.executable}" -c '
import fcntl, sys
try:
    f = open(sys.argv[1], "a")
    fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB)
    res = "unlocked"
except BlockingIOError:
    res = "locked"
open(sys.argv[2], "w").write(res)
' "$a" "{probe}"
      ;;
  esac
done
exec /bin/rm "$@"
""")
        # Hold the chosen server port so the first install refuses cleanly after taking install.lock.
        from tests.helpers import free_port
        busy = free_port()
        sock = socket.socket()
        sock.bind(('127.0.0.1', busy))
        sock.listen(1)
        self.addCleanup(sock.close)
        code, out = self.run_script(self.kit('1.0.1'), '--yes', '--no-setup', '--plain', '--no-hub',
                                    '--ports', f'{busy},{free_port()},{free_port()}')
        self.assertEqual(code, 1, out)
        self.assertTrue(probe.exists(), out)
        self.assertEqual(probe.read_text(), 'locked', 'install.lock must be unlinked while still locked by fd 9')
        self.assertFalse(lock_file.exists())
        self.assertFalse(self.share.exists())
        code, out = self.install('2.0.0', '--no-hub')
        self.assertEqual((code, 'could not lock' in out), (0, False), out)

    @unittest.skipUnless(shutil.which('perl'), 'needs Perl')
    def test_a_disk_that_cannot_lock_files_does_not_stop_the_install(self):
        why = 'This computer could not lock a file (No locks available).'
        self.shim('flock', '#!/bin/sh\necho "No locks available" >&2\nexit 71\n')
        code, out = self.install('1.0.0', '--no-hub')
        self.assertEqual((code, why in out, self.BUSY in out), (0, True, False), out)
        (self.fake / 'flock').unlink()
        self.only_perl('BEGIN { require Errno; *CORE::GLOBAL::flock = sub { $! = Errno::ENOLCK(); 0 } }')
        code, out = self.install('2.0.0', '--no-hub')
        self.assertEqual((code, why in out, self.BUSY in out), (0, True, False), out)

    def test_a_lock_file_that_cannot_be_made_is_said_in_plain_words(self):
        (self.share / 'install.lock').mkdir(parents=True)
        code, out = self.install('1.0.0', '--no-hub')
        self.assertEqual((code, out.strip()), (1, 'install-server.sh: could not write in ~/.local/share/switchboard, so nothing was changed. '
                                                  "Check that the disk isn't full and that the folder is yours."))

    def test_the_installer_goes_on_with_the_updaters_lock(self):
        lock = self.hold()
        os.set_inheritable(lock.fileno(), True)
        # it still holds it when the updater is gone: the hub looks, while the installer asks for its version
        look = self.shim('looks', f"""#!{sys.executable}
import fcntl, sys
with open({str(self.share / 'install.lock')!r}, 'a') as f:
    try:
        fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB)
        said = 'free'
    except OSError:
        said = 'held'
open({str(self.tmp / 'looked')!r}, 'w').write(said)
print('switchboard-hub A')
""")
        p = subprocess.Popen(['bash', str(self.kit('1.0.0')), '--yes', '--no-setup', '--plain', '--no-service', '--no-start',
                              '--hub-binary', str(look)], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                             env=dict(self.env, SWITCHBOARD_LOCK_FD=str(lock.fileno())), pass_fds=(lock.fileno(),))
        lock.close()
        self.assertEqual(p.wait(60), 0)
        self.assertEqual((self.tmp / 'looked').read_text(), 'held')
        self.hold()  # and it's free afterwards

    def test_both_uninstalls_stop_while_an_install_runs_and_change_nothing(self):
        self.assertEqual(self.install('1.0.0', '--no-hub', '--no-start')[0], 0)
        lock = self.hold()
        try:
            code, out = self.run_script(INSTALL / 'install-server.sh', '--uninstall', '--plain')
            self.assertEqual(code, 1, out)
            self.assertIn('already running', out.lower())
            self.assertEqual(self.installed_version(), '1.0.0', 'install-server.sh --uninstall changed nothing')
            code2, out2 = self.run_script(self.bin / 'switchboard', 'uninstall', '--yes')
            self.assertEqual(code2, 1, out2)
            self.assertIn('already running', out2.lower())
            self.assertEqual(self.installed_version(), '1.0.0', 'switchboard uninstall changed nothing')
        finally:
            lock.close()

    def test_an_install_during_uninstall_stops_with_a_plain_message(self):
        self.assertEqual(self.install('1.0.0', '--no-hub', '--no-start')[0], 0)
        # Put a fake sb.py helper whose uninstall pauses briefly while an install tries to run.
        flag_in = self.tmp / 'uninstall_in'
        flag_go = self.tmp / 'uninstall_go'
        sb = self.home / '.claude' / 'switchboard' / 'sb.py'
        sb.parent.mkdir(parents=True, exist_ok=True)
        sb.write_text(f"""import pathlib, time
pathlib.Path({str(flag_in)!r}).write_text('in')
end = time.monotonic() + 30
while not pathlib.Path({str(flag_go)!r}).exists() and time.monotonic() < end:
    time.sleep(0.05)
""")
        p = subprocess.Popen(['bash', str(self.bin / 'switchboard'), 'uninstall', '--yes'],
                             stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                             text=True, env=self.env)
        try:
            end = time.monotonic() + 30
            while not flag_in.exists() and time.monotonic() < end:
                time.sleep(0.05)
            self.assertTrue(flag_in.exists(), 'uninstall reached helper step')
            code, out = self.install('2.0.0', '--no-hub', '--no-start')
            self.assertEqual(code, 1, out)
            self.assertIn('already running', out.lower())
        finally:
            flag_go.write_text('go')
            p.communicate(timeout=30)
        self.assertEqual(p.returncode, 0)
        self.assertFalse((self.share / 'app').exists(), 'uninstall finished cleanly without the install interfering')

    def test_a_lock_on_a_deleted_file_does_not_count_as_held(self):
        from unittest import mock
        sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'server'))
        import selfupdate
        self.assertEqual(self.install('1.0.0', '--no-hub', '--no-start')[0], 0)
        # Hold a lock on an unlinked install.lock file (simulating a deleted lock file), while another process holds the new live lock.
        stale = self.hold()
        (self.share / 'install.lock').unlink()
        live = self.hold()
        try:
            # 1. Passing the deleted lock fd to install-server.sh must NOT bypass the live lock.
            os.set_inheritable(stale.fileno(), True)
            p = subprocess.run(['bash', str(self.kit('2.0.0')), '--yes', '--no-setup', '--plain', '--no-service', '--no-start', '--no-hub'],
                               stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
                               env=dict(self.env, SWITCHBOARD_LOCK_FD=str(stale.fileno())), pass_fds=(stale.fileno(),), timeout=30)
            self.assertEqual(p.returncode, 1, p.stdout)
            self.assertIn('already running', p.stdout.lower())
            # 2. selfupdate.take_lock must refuse while the live lock is held, and acquire a fresh live inode once freed.
            with mock.patch.object(selfupdate, 'SHARE', self.share):
                with self.assertRaises(RuntimeError):
                    selfupdate.take_lock()
        finally:
            stale.close()
            live.close()
        # Once freed, selfupdate.take_lock succeeds and holds the current inode on disk.
        with mock.patch.object(selfupdate, 'SHARE', self.share):
            fd = selfupdate.take_lock()
            try:
                st_fd = os.fstat(fd)
                st_path = os.stat(self.share / 'install.lock')
                self.assertEqual((st_fd.st_dev, st_fd.st_ino), (st_path.st_dev, st_path.st_ino))
            finally:
                os.close(fd)

    def test_after_a_killed_install_the_next_one_goes_back_to_the_server_that_worked(self):
        self.assertEqual(self.install('1.0.0', '--hub-binary', self.hub('A'))[0], 0)
        code, out = self.install('2.0.0', '--hub-binary', str(self.shim('kills', KILLS)))
        self.assertEqual(code, -9, out)
        self.assertEqual(self.installed_version(), '2.0.0')
        self.assertTrue((self.share / 'app.old').is_dir())
        code, out = self.install('3.0.0', '--hub-binary', self.hub('C'), server=BAD_SERVER, wait=3)
        self.assertEqual(code, 1, out)
        self.assertEqual(self.answer(), '1.0.0', out)
        self.assertEqual((self.installed_version(), self.hub_here()), ('1.0.0', 'switchboard-hub A'))
        self.assertEqual(self.leftovers(), [])

    def test_stopped_while_the_old_server_goes_back_it_still_goes_back(self):
        self.assertEqual(self.install('1.0.0', '--no-hub')[0], 0)
        self.shim('mv', STOPS)
        p = subprocess.Popen(['bash', str(self.kit('2.0.0', BAD_SERVER)), '--yes', '--no-setup', '--plain', '--no-service', '--no-hub'],
                             stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                             env=dict(self.env, SWITCHBOARD_INSTALL_WAIT='2'), start_new_session=True)
        self.assertEqual(p.wait(120), 1)
        self.assertTrue(Path(self.env['FAKE_LOG'] + '.once').exists(), 'it was never stopped')
        self.assertEqual(self.answer(), '1.0.0')
        self.assertEqual((self.installed_version(), self.leftovers()), ('1.0.0', []))


class ServerUpdate(Installs):
    def test_failed_hub_restore_keeps_previous_app_until_retry(self):
        old = self.share / 'app.old'
        (old / 'server').mkdir(parents=True)
        (old / 'VERSION').write_text('0.9.0')
        self.bin.mkdir(parents=True, exist_ok=True)
        saved = self.bin / 'switchboard-hub.old'
        saved.write_text('previous hub')
        self.shim('mv', MV)
        self.env['FAIL_AT'] = '*switchboard-hub.old *switchboard-hub'
        code, out = self.install('1.0.0', '--no-start', '--no-hub')
        self.assertNotEqual(code, 0, out)
        self.assertIn('could not be put back as a whole', out)
        self.assertEqual((old / 'VERSION').read_text(), '0.9.0')
        self.assertEqual(saved.read_text(), 'previous hub')

    def test_retry_with_no_python_payload_restores_interrupted_downloads(self):
        saved = self.share / 'downloads/python.old'
        saved.mkdir(parents=True)
        (saved / 'SHA256SUMS').write_text('old')
        code, out = self.install('1.0.0', '--no-hub', '--no-start')
        self.assertEqual(code, 0, out)
        self.assertEqual((self.share / 'downloads/python/SHA256SUMS').read_text(), 'old')

    def test_cancel_before_downloads_keeps_existing_staging(self):
        existing = self.share / 'downloads/python.new'
        existing.mkdir(parents=True)
        (existing / 'notes').write_text('keep')
        cache = self.home / 'Library/Caches/com.apple.python' / str(self.home).lstrip('/') / '.claude/switchboard'
        cache.mkdir(parents=True)
        (cache / 'existing').write_text('keep')
        helper = self.home / '.local/bin/switchboard-node'
        helper.parent.mkdir(parents=True, exist_ok=True)
        helper.write_text('#!/bin/sh\nrm -f "$0"\n')
        helper.chmod(0o755)
        dangling = self.share / 'env'
        dangling.symlink_to(self.share / 'missing')
        linked = """mkdir -p "$HOME/.config/switchboard"
echo '{"hub":"http://127.0.0.1:1"}' > "$HOME/.config/switchboard/node.json"
kill -TERM $PPID"""
        self.shim('mv', MV.replace('kill -TERM $PPID', linked))
        self.env['STOP_AT'] = '*app.new *app'
        code, out = self.install('1.0.0', '--no-hub', '--no-start')
        self.assertEqual(code, 143, out)
        self.assertEqual((existing / 'notes').read_text(), 'keep')
        self.assertTrue(dangling.is_symlink())
        self.assertEqual((cache / 'existing').read_text(), 'keep')
        self.assertTrue(helper.exists())

    def test_env_staging_link_cannot_truncate_settings(self):
        self.share.mkdir(parents=True)
        env = self.share / 'env'
        env.write_text('export MY_OPTION=yes\n')
        (self.share / 'env.new').symlink_to(env)
        code, out = self.install('1.0.0', '--no-hub', '--no-start')
        self.assertNotEqual(code, 0, out)
        self.assertEqual(env.read_text(), 'export MY_OPTION=yes\n')
        self.assertTrue((self.share / 'env.new').is_symlink())


    def test_env_read_failure_keeps_existing_settings(self):
        self.share.mkdir(parents=True)
        env = self.share / 'env'
        env.write_text('export SWITCHBOARD_HUB_LISTEN=127.0.0.1:8132\n')
        self.shim('grep', """#!/bin/sh
case "$*" in *"SWITCHBOARD_TZ="*) exit 2 ;; esac
exec /usr/bin/grep "$@"
""")
        code, out = self.install('1.0.0', '--no-hub', '--no-start')
        self.assertNotEqual(code, 0, out)
        self.assertIn('could not copy', out)
        self.assertEqual(env.read_text(), 'export SWITCHBOARD_HUB_LISTEN=127.0.0.1:8132\n')

    def test_failed_download_swap_restores_previous_files(self):
        live = self.share / 'downloads/node'
        live.mkdir(parents=True)
        (live / 'sb.py').write_text('old')
        self.shim('mv', MV)
        self.env['FAIL_AT'] = '*downloads/node.new *downloads/node'
        code, out = self.install('1.0.0', '--no-hub', '--no-start')
        self.assertNotEqual(code, 0, out)
        self.assertEqual((live / 'sb.py').read_text(), 'old')

    def test_interrupted_download_swap_restores_previous_files(self):
        live = self.share / 'downloads/node'
        live.mkdir(parents=True)
        (live / 'sb.py').write_text('old')
        self.shim('mv', MV)
        self.env['STOP_AT'] = '*downloads/node *downloads/node.old'
        code, out = self.install('1.0.0', '--no-hub', '--no-start')
        self.assertNotEqual(code, 0, out)
        self.assertEqual((live / 'sb.py').read_text(), 'old')

    def test_failed_checksum_keeps_previous_python_downloads(self):
        live = self.share / 'downloads/python'
        live.mkdir(parents=True)
        (live / 'SHA256SUMS').write_text('old')
        kit = self.kit('1.0.0')
        archives = kit.parents[2] / 'python'
        archives.mkdir()
        (archives / 'python-other.tar.gz').write_bytes(b'new')
        self.shim('sha256sum', '#!/bin/sh\nexit 1\n')
        code, out = self.run_script(kit, '--no-service', '--no-hub', '--no-start', '--yes')
        self.assertNotEqual(code, 0, out)
        self.assertEqual((live / 'SHA256SUMS').read_text(), 'old')
        self.assertFalse((live / 'python-other.tar.gz').exists())


    def test_downloads_discard_a_killed_copy_before_hashing(self):
        stage = self.share / 'downloads/node.new'
        stage.mkdir(parents=True)
        (stage / 'SHA256SUMS').write_text('partial')
        (stage / 'stale').write_text('partial')
        code, out = self.install('1.0.0', '--no-hub')
        self.assertEqual(code, 0, out)
        live = stage.with_name('node')
        self.assertFalse((live / 'stale').exists())
        self.assertNotIn('SHA256SUMS', (live / 'SHA256SUMS').read_text())


    def test_an_update_that_does_not_start_puts_the_old_server_back(self):
        code, out = self.install('1.0.0', '--hub-binary', self.hub('A'))
        self.assertEqual(code, 0, out)
        self.assertEqual(self.answer(), '1.0.0')
        self.assertEqual(self.leftovers(), [])

        # the new server exits as soon as it starts
        code, out = self.install('2.0.0', '--hub-binary', self.hub('B'), server=BAD_SERVER, wait=3)
        self.assertEqual(code, 1, out)
        last = [l for l in out.splitlines() if l.strip()][-1]
        self.assertEqual(last, 'install-server.sh: the new server did not start, so the one that was here before '
                               'was put back and started again. See: switchboard logs')
        self.assertEqual(self.installed_version(), '1.0.0')
        self.assertEqual(self.hub_here(), 'switchboard-hub A')
        self.assertEqual(self.answer(), '1.0.0', 'the old server is running again')
        self.assertEqual(self.leftovers(), [])

        # a hub that cannot be used stops the update after the server's files were swapped: they go back too, and
        # the server that was running is never stopped
        pid = (self.share / 'run' / 'server.pid').read_text()
        code, out = self.install('3.0.0', '--hub-binary', str(self.tmp / 'no-such-hub'))
        self.assertEqual(code, 1, out)
        self.assertIn('there is no hub at', out)
        self.assertIn('The server that was here before was put back.', out)
        self.assertEqual(self.installed_version(), '1.0.0')
        self.assertEqual((self.share / 'run' / 'server.pid').read_text(), pid)
        self.assertEqual(self.answer(), '1.0.0')
        self.assertEqual(self.leftovers(), [])

        # and an update that starts replaces both, keeping nothing of the old one but the release key when it brings none
        (self.share / 'app' / 'server' / 'update.pub').write_text('the key\n')
        code, out = self.install('4.0.0', '--hub-binary', self.hub('B'))
        self.assertEqual(code, 0, out)
        self.assertEqual(self.answer(), '4.0.0')
        self.assertEqual(self.installed_version(), '4.0.0')
        self.assertEqual((self.share / 'app' / 'server' / 'update.pub').read_text(), 'the key\n')
        self.assertEqual(self.hub_here(), 'switchboard-hub B')
        self.assertEqual(self.leftovers(), [])

        code, out = self.run_script(self.bin / 'switchboard', 'stop')
        self.assertEqual(code, 0, out)
        self.assertIsNone(self.answer(within=0.5))

    def test_put_back_names_refused_part_when_launcher_refuses_it(self):
        # macOS launchd stand-in: initial install works, then on put-back launchd refuses com.switchboard.hub (#565)
        self.shim('uname', UNAME % 'Darwin')
        self.shim('launchctl', '''#!/bin/sh
echo "launchctl $*" >> "$FAKE_LOG"
case "$1" in
  print)
    case "$2" in *com.switchboard.hub) exit 113 ;; esac
    printf '    state = running\\n'
    exit 0 ;;
  bootstrap|kickstart)
    if [ -f "$FAKE_LOG.refuse_hub" ]; then
      case "$*" in *com.switchboard.hub*) echo "Bootstrap failed: 5" >&2; exit 5 ;; esac
    fi
    exit 0 ;;
esac
exit 0
''')
        kit1 = self.kit('1.0.0')
        code, out = self.run_script(kit1, '--yes', '--no-setup', '--plain', '--service', '--no-start', '--hub-binary', self.hub('A'))
        self.assertEqual(code, 0, out)
        Path(self.env['FAKE_LOG'] + '.refuse_hub').write_text('1')
        kit2 = self.kit('2.0.0', server=BAD_SERVER)
        code, out = self.run_script(kit2, '--yes', '--no-setup', '--plain', '--hub-binary', self.hub('B'),
                                    SWITCHBOARD_INSTALL_WAIT='2', SWITCHBOARD_SETTLE='1')
        self.assertEqual(code, 1, out)
        last = [l for l in out.splitlines() if l.strip()][-1]
        self.assertNotIn('started again', last)
        self.assertIn('did not start: hub', last)
        self.assertIn('switchboard start --missing', last)

    def has_hub(self):
        """What the installed server would say (serverctl.hub_installed)."""
        code = 'import serverctl; serverctl.mode = lambda: "plain"; print(serverctl.hub_installed())'
        env = {k: v for k, v in self.env.items() if k != 'SWITCHBOARD_HUB_URL'}
        r = subprocess.run([sys.executable, '-c', code], env=dict(env, PYTHONPATH=str(ROOT / 'server')), capture_output=True, text=True)
        return r.stdout.strip() or r.stderr

    def hub_pid(self):
        return int((self.share / 'run' / 'hub.pid').read_text())

    def test_no_hub_removes_the_hub_that_was_there_and_a_later_install_can_bring_one_back(self):
        code, out = self.install('1.0.0', '--hub-binary', self.hub('A'))
        self.assertEqual((code, self.has_hub()), (0, 'True'), out)
        pid = self.hub_pid()

        # an update without one that does not start leaves the old server, with its hub
        code, out = self.install('2.0.0', '--no-hub', server=BAD_SERVER, wait=3)
        self.assertEqual((code, self.hub_here(), self.answer(), self.leftovers()), (1, 'switchboard-hub A', '1.0.0', []), out)
        self.assertNotEqual(self.hub_pid(), pid, 'the hub was started again')
        pid = self.hub_pid()
        os.kill(pid, 0)

        code, out = self.install('3.0.0', '--no-hub')
        self.assertEqual((code, self.answer(), self.leftovers()), (0, '3.0.0', []), out)
        self.assertIn('The hub that was here is stopped and removed (--no-hub).', out)
        self.assertFalse((self.bin / 'switchboard-hub').exists())
        self.assertRaises(ProcessLookupError, os.kill, pid, 0)
        self.assertEqual(self.has_hub(), 'False')

        code, out = self.install('4.0.0', '--no-hub')
        self.assertEqual(code, 0, out)
        self.assertNotIn('The hub that was here', out)

        code, out = self.install('5.0.0', '--hub-binary', self.hub('B'))
        self.assertEqual((code, self.hub_here(), self.has_hub()), (0, 'switchboard-hub B', 'True'), out)
        os.kill(self.hub_pid(), 0)

    def test_a_copy_without_a_hub_leaves_the_one_that_is_installed(self):
        code, out = self.install('1.0.0', '--hub-binary', self.hub('A'))
        self.assertEqual(code, 0, out)
        code, out = self.install('2.0.0')
        self.assertEqual((code, self.hub_here()), (0, 'switchboard-hub A'), out)
        self.assertIn('the one that is installed stays as it is', out)
        os.kill(self.hub_pid(), 0)

    def test_no_hub_takes_its_service_too_and_a_failed_update_puts_it_back(self):
        for system, unit, off in (('Linux', '.config/systemd/user/switchboard-hub.service', '--user disable --now switchboard-hub'),
                                  ('Darwin', 'Library/LaunchAgents/com.switchboard.hub.plist', 'com.switchboard.hub')):
            with self.subTest(system):
                self.shim('uname', UNAME % system)
                self.shim('systemctl', LOGGED)
                self.shim('launchctl', LOGGED)
                log, unit = Path(self.env['FAKE_LOG']), self.home / unit
                def install(version, *args, server=GOOD_SERVER):
                    log.write_text('')
                    return self.run_script(self.kit(f'{version}-{system}', server), '--yes', '--no-setup', '--plain', '--no-link', *args,
                                           SWITCHBOARD_INSTALL_WAIT='1')
                code, out = install('1', '--service', '--no-start', '--hub-binary', self.hub('A'))
                self.assertEqual(code, 0, out)
                was = unit.read_text()
                shutil.rmtree(self.share / 'app.old', ignore_errors=True)
                code, out = install('2', '--no-hub')  # (nothing answers: the services are stand-ins)
                self.assertEqual((code, self.hub_here()), (1, 'switchboard-hub A'), out)
                self.assertEqual((unit.read_text(), list(unit.parent.glob('*.old'))), (was, []))
                code, out = install('3', '--no-start', '--no-hub')
                self.assertEqual((code, unit.exists(), (self.bin / 'switchboard-hub').exists()), (0, False, False), out)
                self.assertEqual([p for p in [*self.bin.iterdir(), *unit.parent.iterdir()] if p.name.endswith('.old')], [])
                self.assertIn(off, log.read_text())

    def test_a_first_install_that_does_not_start_says_so_and_has_nothing_to_put_back(self):
        code, out = self.install('1.0.0', '--no-hub', server=BAD_SERVER, wait=2)
        self.assertEqual(code, 1, out)
        self.assertEqual([l for l in out.splitlines() if l.strip()][-1],
                         'install-server.sh: the server did not start. See: switchboard logs')
        self.assertEqual(self.installed_version(), '1.0.0')

    APP = b'\x7fELF\x02\x00 SwitchboardDesktop/0.9.22'

    def page_line(self):
        """The download page's Linux line, run with a stand-in download of the app."""
        page = (INSTALL.parents[1] / 'native/scripts/download/index.html').read_text()
        line = html.unescape(re.search(r'id="cmd-linux">(.*?)</code>', page)[1])
        self.assertEqual(line.count('{{'), 2)
        self.shim('curl', '#!/bin/sh\nwhile [ "$1" != -o ]; do shift; done\nprintf "\\177ELF SwitchboardDesktop/2" > "$2"\n')
        self.shim('setsid', '#!/bin/sh\necho "$@" > "$HOME/opened"\n')
        script = self.tmp / 'line.sh'
        script.write_text(line)
        code, out = self.run_script(script)
        self.assertEqual(code, 0, out)
        (self.fake / 'curl').unlink()

    def is_command(self):
        return (self.bin / 'switchboard').read_bytes() == (INSTALL / 'switchboard').read_bytes()

    @unittest.skipUnless(sys.platform.startswith('linux'), 'the Linux app')
    def test_the_app_after_the_server_leaves_the_command_alone(self):
        self.assertEqual(self.install('1.0.0', '--no-hub')[0], 0)
        self.page_line()
        self.assertTrue(self.is_command())
        self.assertIn(b'SwitchboardDesktop/2', (self.bin / 'switchboard-app').read_bytes())
        self.assertEqual((self.home / 'opened').read_text().strip(), f'-f {self.bin}/switchboard-app')
        # an update of the server, and its uninstall, leave the app alone
        self.assertEqual(self.install('2.0.0', '--no-hub')[0], 0)
        code, out = self.run_script(self.bin / 'switchboard', 'uninstall', '--yes')
        self.assertEqual(code, 0, out)
        self.assertEqual([p.name for p in self.bin.iterdir()], ['switchboard-app'], out)

    @unittest.skipUnless(sys.platform.startswith('linux'), 'the Linux app')
    def test_the_server_after_an_app_with_the_old_name_moves_the_app(self):
        self.bin.mkdir(parents=True)
        (self.bin / 'switchboard').write_bytes(self.APP)
        (self.bin / 'switchboard').chmod(0o755)
        menu = self.home / '.local/share/applications/switchboard.desktop'
        menu.parent.mkdir(parents=True)
        menu.write_text(f'[Desktop Entry]\nExec={self.bin}/switchboard\nIcon=switchboard\n')
        # its uninstaller does not take the app for the command
        self.run_script(self.kit('0.9.0'), '--uninstall', '--plain')
        self.assertEqual((self.bin / 'switchboard').read_bytes(), self.APP)
        code, out = self.install('1.0.0', '--no-hub')
        self.assertEqual(code, 0, out)
        self.assertIn('The desktop app is now ~/.local/bin/switchboard-app', out)
        self.assertTrue(self.is_command())
        self.assertEqual((self.bin / 'switchboard-app').read_bytes(), self.APP)
        self.assertTrue(os.access(self.bin / 'switchboard-app', os.X_OK))
        self.assertEqual(menu.read_text(), f'[Desktop Entry]\nExec={self.bin}/switchboard-app\nIcon=switchboard\n')

    @unittest.skipUnless(sys.platform.startswith('linux'), 'the Linux app')
    def test_the_server_after_an_app_that_moved_itself_takes_only_its_link(self):
        self.bin.mkdir(parents=True)
        (self.bin / 'switchboard-app').write_bytes(self.APP)
        (self.bin / 'switchboard').symlink_to('switchboard-app')
        code, out = self.install('1.0.0', '--no-hub')
        self.assertEqual(code, 0, out)
        self.assertTrue(self.is_command() and not (self.bin / 'switchboard').is_symlink())
        self.assertEqual((self.bin / 'switchboard-app').read_bytes(), self.APP)

    @unittest.skipUnless(sys.platform.startswith('linux'), 'the Linux app')
    def test_the_menu_entry_still_opens_an_app_that_is_kept_somewhere_else(self):
        self.bin.mkdir(parents=True)
        app = self.home / 'Apps' / 'Switchboard'
        app.parent.mkdir()
        app.write_bytes(self.APP)
        (self.bin / 'switchboard').symlink_to(os.path.relpath(app, self.bin))
        menu = self.home / '.local/share/applications/switchboard.desktop'
        menu.parent.mkdir(parents=True)
        menu.write_text('[Desktop Entry]\nExec=switchboard --x\n')
        code, out = self.install('1.0.0', '--no-hub')
        self.assertEqual(code, 0, out)
        self.assertTrue(self.is_command() and not (self.bin / 'switchboard').is_symlink())
        self.assertEqual(menu.read_text(), f'[Desktop Entry]\nExec={self.bin}/switchboard-app --x\n')
        self.assertEqual((self.bin / 'switchboard-app').resolve(), app.resolve())
        self.assertEqual(app.read_bytes(), self.APP)

    @unittest.skipUnless(sys.platform.startswith('linux'), 'the Linux app')
    def test_the_menu_entry_of_an_app_whose_name_is_the_commands_in_capitals(self):
        # On some disks Switchboard and switchboard are one file. A link plays that here.
        for exec_ in (f'{self.bin}/Switchboard', 'Switchboard'):
            with self.subTest(exec_):
                shutil.rmtree(self.bin, ignore_errors=True)
                self.bin.mkdir(parents=True)
                (self.bin / 'switchboard').write_bytes(self.APP)
                (self.bin / 'Switchboard').symlink_to('switchboard')
                menu = self.home / '.local/share/applications/switchboard.desktop'
                menu.parent.mkdir(parents=True, exist_ok=True)
                menu.write_text(f'[Desktop Entry]\nExec={exec_} --x\n')
                shutil.rmtree(self.tmp / 'kit-1.0.0', ignore_errors=True)
                code, out = self.install('1.0.0', '--no-hub')
                self.assertEqual(code, 0, out)
                self.assertTrue(self.is_command())
                self.assertEqual(menu.read_text(), f'[Desktop Entry]\nExec={self.bin}/switchboard-app --x\n')

    @unittest.skipUnless(sys.platform.startswith('linux'), 'the Linux app')
    def test_another_program_with_the_commands_name_is_moved_aside(self):
        """An app from before October 12 has nothing in it that says what it is."""
        old = b'\x7fELF\x02\x00 an older app'
        self.bin.mkdir(parents=True)
        (self.bin / 'switchboard').write_bytes(old)
        (self.bin / 'switchboard').chmod(0o755)
        self.run_script(self.kit('0.9.0'), '--uninstall', '--plain')
        self.assertEqual((self.bin / 'switchboard').read_bytes(), old)
        code, out = self.install('1.0.0', '--no-hub')
        self.assertEqual(code, 0, out)
        self.assertTrue(self.is_command())
        self.assertEqual((self.bin / 'switchboard-before').read_bytes(), old)
        self.assertIn('A program that was at ~/.local/bin/switchboard is now ~/.local/bin/switchboard-before', out)

    @unittest.skipUnless(sys.platform.startswith('linux'), 'the Linux app')
    def test_an_app_is_never_moved_over_another_file(self):
        self.bin.mkdir(parents=True)
        (self.bin / 'switchboard').write_bytes(self.APP)
        (self.bin / 'switchboard-app').write_text('mine')
        code, out = self.install('1.0.0', '--no-hub')
        self.assertNotEqual(code, 0)
        self.assertIn('~/.local/bin/switchboard-app is taken', out)
        self.assertEqual((self.bin / 'switchboard').read_bytes(), self.APP)
        self.assertEqual((self.bin / 'switchboard-app').read_text(), 'mine')

    def test_first_install_never_writes_through_a_staging_link(self):
        self.bin.mkdir(parents=True)
        mine = self.home / 'notes'
        mine.write_text('keep')
        link = self.bin / 'switchboard.new'
        link.symlink_to(mine)
        code, out = self.install('1.0.0', '--no-hub', '--no-start')
        self.assertNotEqual(code, 0, out)
        self.assertTrue(link.is_symlink())
        self.assertEqual(mine.read_text(), 'keep')

    def test_foreign_script_and_backup_survive_install_and_uninstall(self):
        self.bin.mkdir(parents=True)
        ctl = self.bin / 'switchboard'
        backup = self.bin / 'switchboard.before'
        backup.write_text('my backup')
        ctl.write_text('#!/bin/sh\necho mine')
        code, out = self.install('1.0.0', '--no-hub', '--no-start')
        self.assertEqual(code, 0, out)
        self.assertEqual(backup.read_text(), 'my backup')
        self.assertEqual((self.bin / 'switchboard-before').read_text(), '#!/bin/sh\necho mine')
        ctl.write_text('#!/bin/sh\ntouch "$HOME/ran"')
        self.run_script(INSTALL / 'install-server.sh', '--uninstall', '--plain')
        self.assertTrue(ctl.exists())
        self.assertFalse((self.home / 'ran').exists())

    def test_start_command_works_outside_path_and_missing_paths_are_named(self):
        for flag in ('--hub-binary', '--node-dir'):
            code, out = self.run_script(INSTALL / 'install-server.sh', flag)
            self.assertNotEqual(code, 0)
            self.assertIn(flag + ' needs', out)
        code, out = self.install('1.0.0', '--no-hub', '--no-start')
        self.assertEqual(code, 0, out)
        self.assertIn('~/.local/bin/switchboard start', out)

    def test_a_standby_has_the_parts_of_a_home_computer_and_nothing_running(self):
        code, out = self.run_script(self.kit('1.0.0'), '--yes', '--plain', '--standby', '--hub-binary', self.hub('A'))
        self.assertEqual(code, 0, out)
        lines = [l for l in out.splitlines() if l.strip()]
        self.assertEqual(lines[-2:], [
            'Installed as a standby: nothing runs. This computer can take over as the home computer.',
            'On the home computer, run: switchboard-node home move <this computer>'], out)
        # what switchboard-node looks for before it says this computer can take over (sb-node home.rs)
        self.assertTrue((self.share / 'app' / 'server' / 'server.py').is_file())
        self.assertTrue((self.bin / 'switchboard').is_file())
        self.assertIsNone(self.answer(within=1.0), 'nothing was started')
        self.assertFalse((self.home / '.config/switchboard/node.json').exists(), 'and it is linked to nothing')
        for d in ('Library/LaunchAgents', '.config/systemd/user'):
            self.assertFalse(any((self.home / d).glob('*switchboard*')), 'nothing starts with the computer')

    def test_a_server_left_moved_aside_by_a_killed_run_is_put_back_first(self):
        old = self.share / 'app.old'
        (old / 'server').mkdir(parents=True)
        (old / 'VERSION').write_text('0.9.0\n')
        # this update's hub cannot be used, so it stops after the swap: what goes back is the server found aside
        code, out = self.install('1.0.0', '--no-start', '--hub-binary', str(self.tmp / 'no-such-hub'))
        self.assertEqual(code, 1, out)
        self.assertEqual(self.installed_version(), '0.9.0')
        self.assertFalse(old.exists())


# setup.py as the installer uses it. The real one talks to port 8130, which on this computer may be a server in use.
STAND_IN_SETUP = '''import os, sys
with open(os.environ['FAKE_LOG'], 'a') as f:
    f.write('setup ' + ' '.join(sys.argv[1:]) + '\\n')
print(os.environ.get('FAKE_SETUP_SAYS', 'On now:'))
sys.exit(int(os.environ.get('FAKE_SETUP_CODE', '0')))
'''


class OptionalSettings(Installs):
    def kit(self, version, server=GOOD_SERVER):
        script = super().kit(version, server)
        (script.parent / 'setup.py').write_text(STAND_IN_SETUP)
        return script

    def go(self, version, *args, **env):
        return self.run_script(self.kit(version), '--yes', '--no-setup', '--plain', '--no-service', '--no-hub', *args,
                               SWITCHBOARD_INSTALL_WAIT='20', **env)

    def calls(self):
        log = Path(self.env['FAKE_LOG'])
        return [l for l in log.read_text().splitlines() if l.startswith('setup ')] if log.exists() else []

    def test_an_install_with_nobody_there_changes_only_what_it_was_told(self):
        code, out = self.go('1.0.0')
        self.assertEqual(code, 0, out)
        self.assertNotIn('== Optional settings', out)
        self.assertEqual(self.calls(), [], 'without --set nothing is asked and nothing is set')
        code, out = self.go('2.0.0', '--set', 'ai_chat_names=on', '--set', 'notifications=off')
        self.assertEqual(code, 0, out)
        self.assertIn('== Optional settings', out)
        self.assertEqual(self.calls(), ['setup --set ai_chat_names=on,notifications=off'])

    def test_a_setting_that_is_not_one_is_said_and_the_install_goes_on(self):
        code, out = self.go('1.0.0', '--set', 'nope=on', FAKE_SETUP_CODE='1', FAKE_SETUP_SAYS='nope is not a setting')
        self.assertEqual(code, 0, out)
        self.assertIn('nope is not a setting', out)
        self.assertIn('None of the optional settings changed.', out)
        self.assertEqual(self.answer(), '1.0.0')

    def test_what_cannot_work_is_refused_before_anything_is_installed(self):
        script = self.kit('1.0.0')
        for args in (['--set', 'ai_chat_names'], ['--set', 'ai_chat_names=on', '--no-start'], ['--set']):
            code, out = self.run_script(script, '--yes', '--plain', '--no-hub', *args)
            self.assertEqual(code, 2, out)
            self.assertFalse(self.share.exists(), out)


# switchboard-node as the installer uses it: pair writes node.json, install puts the program in ~/.local/bin.
LINK_NODE = '''#!/bin/sh
echo "node $*" >> "$FAKE_LOG"
case "$1" in
  pair) [ -z "${FAKE_PAIR_FAILS:-}" ] || { echo "That code is not known." >&2; exit 1; }
        mkdir -p "$HOME/.config/switchboard"
        printf '{"hub": "%s", "machine": "box", "token": "t"}\\n' "$2" > "$HOME/.config/switchboard/node.json"
        echo "Linked as box to the hub at $2." ;;
  install) [ -z "${FAKE_INSTALL_FAILS:-}" ] || { echo "launchd said no." >&2; exit 1; }
           mkdir -p "$HOME/.local/bin"; cp "$0" "$HOME/.local/bin/switchboard-node"; chmod 755 "$HOME/.local/bin/switchboard-node" ;;
  run) exit 0 ;;
  *) exit 2 ;;
esac
'''


class FakeHub:
    """The hub's two routes for the server on its own computer, with what it was asked."""

    def __init__(self):
        hub = self
        self.nodes, self.asked, self.codes, self.refuse = [], [], 0, False

        class H(http.server.BaseHTTPRequestHandler):
            def answer(self, code, body):
                data = json.dumps(body).encode()
                self.send_response(code)
                self.send_header('Content-Length', str(len(data)))
                self.end_headers()
                self.wfile.write(data)

            def do_GET(self):
                hub.asked.append(('GET', self.path, dict(self.headers)))
                self.answer(200, {'ok': True, 'nodes': hub.nodes}) if self.path == '/internal/nodes' else self.answer(404, {})

            def do_POST(self):
                self.rfile.read(int(self.headers.get('Content-Length') or 0))
                hub.asked.append(('POST', self.path, dict(self.headers)))
                if self.path != '/internal/pair' or hub.refuse:
                    return self.answer(500, {'ok': False, 'error': 'no'})
                hub.codes += 1
                self.answer(200, {'ok': True, 'code': f'CODE{hub.codes}', 'expires': 600})

            def log_message(self, *a):
                pass
        self.httpd = http.server.ThreadingHTTPServer(('127.0.0.1', 0), H)
        self.addr = f'127.0.0.1:{self.httpd.server_address[1]}'
        threading.Thread(target=self.httpd.serve_forever, daemon=True).start()

    def close(self):
        self.httpd.shutdown()
        self.httpd.server_close()


class SelfLink(Installs):
    """The first computer links itself: after a start, with no node.json here and no computers on the server."""

    def setUp(self):
        super().setUp()
        self.fakehub = FakeHub()
        self.addCleanup(self.fakehub.close)
        self.env['SWITCHBOARD_HUB_URL'] = f'http://{self.fakehub.addr}'
        self.node_json = self.home / '.config' / 'switchboard' / 'node.json'
        self.helper = self.home / '.claude' / 'switchboard' / 'sb.py'

    def kit(self, version, server=GOOD_SERVER, node=True):
        shutil.rmtree(self.tmp / f'kit-{version}', ignore_errors=True)
        script = super().kit(version, server)
        if node:
            dist = script.parents[2] / 'native' / 'dist'
            dist.mkdir(parents=True)
            for n in ('switchboard-node-mac', 'switchboard-node-linux'):
                (dist / n).write_text(LINK_NODE)
        return script

    def go(self, version='1.0.0', *args, **env):
        self.env.update(env)
        code, out = self.install(version, '--hub-binary', self.hub('A'), *args)
        self.assertEqual(code, 0, out)
        self.assertEqual(self.answer(), version, 'the server runs whatever became of the link')
        return out

    def node_calls(self):
        log = Path(self.env['FAKE_LOG'])
        return [l[5:] for l in log.read_text().splitlines() if l.startswith('node ')] if log.exists() else []

    def test_fresh_link_turns_on_keys_without_minting_an_offer(self):
        for version in ('1.0.0', '2.0.0'):
            script = self.kit(version)
            (script.parents[2] / 'server' / 'keys.py').write_text(
                "import sys\nif 'on' in sys.argv: print('enabled')\nelse: print('off')\n")
            code, out = self.run_script(script, '--yes', '--no-setup', '--plain', '--no-service',
                                        '--hub-binary', self.hub('A'), SWITCHBOARD_INSTALL_WAIT='20')
            self.assertEqual(code, 0, out)
            self.assertEqual('== Keys' in out, version == '1.0.0')
            self.assertEqual(self.fakehub.codes, 1)

    def test_a_first_install_links_this_computer_and_an_update_does_not_link_it_again(self):
        out = self.go()
        self.assertIn('== This computer\nThis computer is linked to its own server, so its chats show on the board.', out)
        self.assertEqual(self.started(self.node_calls())[:2], [f'pair {self.fakehub.addr} CODE1', 'install'])
        self.assertEqual(json.loads(self.node_json.read_text())['hub'], self.fakehub.addr)
        self.assertTrue(self.helper.is_file(), 'the helper for Claude Code is put in place too')
        self.assertTrue((self.bin / 'switchboard-node').is_file())
        # the hub answers only this computer's own programs: JSON, a loopback Host, nothing a browser would add
        method, path, headers = [a for a in self.fakehub.asked if a[0] == 'POST'][0]
        self.assertEqual((path, headers.get('Content-Type'), headers.get('Host')), ('/internal/pair', 'application/json', self.fakehub.addr))
        self.assertNotIn('Origin', headers)

        asked = len(self.fakehub.asked)
        out = self.go('2.0.0')
        self.assertNotIn('This computer', out)
        self.assertEqual((self.fakehub.codes, len(self.fakehub.asked)), (1, asked), 'the hub is not even asked')
        self.assertEqual(len([c for c in self.node_calls() if c.startswith('pair')]), 1)

    def test_a_server_that_has_computers_already_is_left_as_it_is(self):
        self.fakehub.nodes = [{'name': 'studio'}]
        out = self.go()
        self.assertIn('This server has other computers already, so this one was not linked. To link it too, run: switchboard link', out)
        self.fakehub.nodes = []
        cfg = self.home / '.config' / 'switchboard'
        for text in ('{"machines": [{"name": "lab", "target": "you@lab"}]}', 'not json'):
            (cfg / 'fleet.json').write_text(text)
            out = self.go('2.0.0')
            self.assertIn('was not linked', out)
        self.assertEqual((self.fakehub.codes, self.node_calls(), self.node_json.exists(), self.helper.exists()), (0, [], False, False))
        # asked for by name, it links whatever the server has
        (cfg / 'fleet.json').write_text('{"machines": []}')
        self.fakehub.nodes = [{'name': 'studio'}]
        code, out = self.run_script(self.bin / 'switchboard', 'link')
        self.assertEqual((code, out), (0, 'This computer is linked to its own server.\n'))

    def test_a_link_that_fails_leaves_a_working_server_and_the_line_to_run(self):
        for why, env, said in (('the hub gives no code', {}, 'The hub on this computer gave no code.'),
                               ('the code is turned down', {'FAKE_PAIR_FAILS': '1'}, 'That code is not known.'),
                               ('the hub does not answer', {'SWITCHBOARD_HUB_URL': f'http://127.0.0.1:{free_port()}'},
                                'The hub on this computer did not answer.')):
            with self.subTest(why=why):
                self.fakehub.refuse = why == 'the hub gives no code'
                out = self.go(**env)
                self.assertIn(f'This computer could not be linked to its own server:\n  {said}\n'
                              'The server is installed and running. To link this computer, run: switchboard link\n', out)
                self.assertFalse(self.node_json.exists())
        # that line then links it, once
        self.fakehub.refuse = False
        self.env.update(FAKE_PAIR_FAILS='', SWITCHBOARD_HUB_URL=f'http://{self.fakehub.addr}')
        code, out = self.run_script(self.bin / 'switchboard', 'link')
        self.assertEqual((code, out), (0, 'This computer is linked to its own server.\n'))
        codes = self.fakehub.codes
        code, out = self.run_script(self.bin / 'switchboard', 'link')
        self.assertEqual(code, 3, out)
        self.assertIn('This computer is linked already.', out)
        self.assertEqual(self.fakehub.codes, codes)

    def test_a_link_saved_but_not_set_to_run_is_finished_by_the_line_without_a_second_code(self):
        self.shim('uname', UNAME % 'Darwin')  # (where the node sets itself up as a service)
        self.shim('launchctl', LOGGED)
        out = self.go('1.0.0', FAKE_INSTALL_FAILS='1')
        self.assertIn('The link is saved, but switchboard-node could not be set to run when you log in.', out)
        self.assertIn('To link this computer, run: switchboard link', out)
        self.assertTrue(self.node_json.exists())
        out = self.go('2.0.0')  # an update does not try again by itself
        self.assertNotIn('This computer', out)
        self.env['FAKE_INSTALL_FAILS'] = ''
        code, out = self.run_script(self.bin / 'switchboard', 'link')
        self.assertEqual((code, out), (0, 'This computer is linked to its own server.\n'))
        self.assertEqual(self.fakehub.codes, 1)
        self.assertEqual([c for c in self.node_calls() if c != 'run'], [f'pair {self.fakehub.addr} CODE1', 'install', 'install'])

    def test_nothing_is_linked_when_asked_not_to_or_without_a_hub_or_a_node_for_this_computer(self):
        out = self.go('1.0.0', '--no-link')
        self.assertNotIn('This computer', out)
        code, out = self.install('2.0.0', '--no-hub')
        self.assertEqual(code, 0, out)
        self.assertNotIn('This computer', out)
        self.assertEqual((self.fakehub.asked, self.node_calls()), ([], []))
        # a kit with no switchboard-node for this kind of computer says so, and the install still succeeds
        script = self.kit('3.0.0', node=False)
        code, out = self.run_script(script, '--yes', '--no-setup', '--plain', '--no-service', '--hub-binary', self.hub('A'))
        self.assertEqual(code, 0, out)
        self.assertIn('  This server has no switchboard-node for this kind of computer.\n', out)
        self.assertEqual(self.fakehub.codes, 0)


# A server that answers setup, and switchboard-node for a home computer with keys on.
JSON_SERVER = GOOD_SERVER.replace('VERSION.encode()', "b'{\"machines\": [], \"options\": [], \"new\": []}'")
KEYS_NODE = '''#!/bin/sh
[ "$1" = code ] && { echo "CODE-1"; exit 0; }
exit 2
'''


class KeysStay(Installs):
    """Keys chosen once stay through setup and through the installer run again (#321)."""

    def setUp(self):
        super().setUp()

        class Control(http.server.BaseHTTPRequestHandler):  # the node's own page: it is up
            def do_GET(self):
                self.send_response(200)
                self.send_header('Content-Length', '2')
                self.end_headers()
                self.wfile.write(b'{}')

            def log_message(self, *a):
                pass
        control = http.server.HTTPServer(('127.0.0.1', free_port(lease=self.addCleanup)), Control)
        threading.Thread(target=control.serve_forever, daemon=True).start()
        self.addCleanup(control.server_close)
        self.addCleanup(control.shutdown)
        self.env.update(SWITCHBOARD_NODE_CONTROL=f'http://127.0.0.1:{control.server_address[1]}', SWITCHBOARD_PORT=str(self.port),
                        SWITCHBOARD_KEYS_WAIT='1')
        self.bin.mkdir(parents=True)
        (self.bin / 'switchboard-node').write_text(KEYS_NODE)
        (self.bin / 'switchboard-node').chmod(0o755)
        self.server_json = self.home / '.config' / 'switchboard' / 'server.json'
        self.server_json.parent.mkdir(parents=True)

    def kit(self, version, server=GOOD_SERVER):
        script = super().kit(version, server)
        for f in (ROOT / 'server').glob('*.py'):
            if f.name != 'server.py':
                shutil.copy(f, script.parents[2] / 'server' / f.name)
        # Setup needs candidate addresses only from the test computer.
        with (script.parents[2] / 'server' / 'addresses.py').open('a', encoding='utf-8') as file:
            file.write("\nAddresses.home_ip = lambda self: '192.0.2.9'\nAddresses.tailscale_status = lambda self: ''\n")
        return script

    def go(self, version):
        code, out = self.install(version, '--keys', '--no-link', '--hub-binary', self.hub('A'), server=JSON_SERVER)
        self.assertEqual(code, 0, out)
        return out

    def test_a_new_install_with_keys_still_has_them_after_setup(self):
        self.server_json.write_text('{"bind": ["0.0.0.0"], "hosts": ["tower"], "origins": [], "peers": ["203.0.113.0/24"]}')
        out = self.go('1.0.0')
        self.assertIn('Keys are on: use a pairing link', out)
        code, out = self.run_script(self.bin / 'switchboard', 'setup', '--yes', '--address', '192.0.2.9')
        self.assertEqual(code, 0, out)
        d = json.loads(self.server_json.read_text())
        self.assertIn(f'Connect by address and enter 192.0.2.9:{self.port}', out)
        self.assertNotIn('in a browser', out)
        self.assertEqual((d['keys'], d['peers'], d['hosts'][0]), ('both', ['203.0.113.0/24'], '192.0.2.9'))

    def test_keys_only_is_not_opened_by_running_the_installer_with_keys_again(self):
        text = '{"bind": ["0.0.0.0"], "hosts": ["tower"], "origins": [], "keys": "only"}'
        self.server_json.write_text(text)
        out = self.go('1.0.0')
        self.assertEqual(self.server_json.read_text(), text)
        self.assertIn('Keys only is on here and stays on.', out)
        self.assertNotIn('Keys are on:', out)
        self.assertIn('CODE-1', out)
        code, out = self.run_script(self.bin / 'switchboard', 'setup', '--yes', '--address', '192.0.2.9')
        self.assertEqual(code, 0, out)
        self.assertEqual(json.loads(self.server_json.read_text())['keys'], 'only')
        self.assertIn('~/.local/bin/switchboard code', out)
        self.assertNotIn('in a browser', out)
        self.assertNotIn('Connect by address', out)

    def test_settings_added_to_env_stay(self):
        self.share.mkdir(parents=True)
        listen = f"127.0.0.1:{self.env['SWITCHBOARD_HUB_PORT']}"
        (self.share / 'env').write_text(f'export SWITCHBOARD_TZ=Old/Zone\nexport SWITCHBOARD_HUB_LISTEN={listen}\n')
        self.go('1.0.0')
        self.assertEqual((self.share / 'env').read_text(), f'export SWITCHBOARD_HUB_LISTEN={listen}\nexport SWITCHBOARD_TZ=UTC\n')


NODE = '''#!/bin/sh
echo "$*" >> "$FAKE_LOG"
[ "$1" = uninstall ] || exit 2
rm -f "$HOME/.config/switchboard/node.json" "$0"
echo "Removed the program: $0"
'''


class Uninstall(Scripts):
    """--uninstall and a switchboard-node on the same machine: the installer never put it there."""

    def node(self, hub):
        cfg = self.home / '.config' / 'switchboard'
        cfg.mkdir(parents=True, exist_ok=True)
        (cfg / 'node.json').write_text('{\n  "hub": "%s",\n  "machine": "lab",\n  "token": "t"\n}\n' % hub)
        self.bin.mkdir(parents=True, exist_ok=True)
        p = self.bin / 'switchboard-node'
        p.write_text(NODE)
        p.chmod(0o755)
        (self.bin / 'switchboard-hub').write_text('x')
        self.shim('launchctl', LOGGED)
        self.shim('systemctl', LOGGED)
        return p, cfg / 'node.json'

    def uninstall(self):
        code, out = self.run_script(INSTALL / 'install-server.sh', '--uninstall', '--plain')
        self.assertEqual(code, 0, out)
        self.assertFalse((self.bin / 'switchboard-hub').exists(), 'the server itself is removed either way')
        return out

    def test_a_node_linked_to_another_server_is_left_and_said(self):
        for hub in ('192.0.2.10:8132', 'tower.example.com:8132', '[2001:db8::1]:8132', 'http://192.0.2.10:8151/', ''):
            with self.subTest(hub=hub):
                node, cfg = self.node(hub)
                out = self.uninstall()
                self.assertTrue(node.exists() and cfg.exists(), out)
                self.assertIn('still linked to a Switchboard server', out)
                self.assertIn('switchboard-node uninstall', out)
                calls = (self.tmp / 'calls.log').read_text() if (self.tmp / 'calls.log').exists() else ''
                self.assertNotIn('uninstall', calls, 'the node was not even asked')

    def test_a_node_linked_to_this_machines_own_hub_goes_with_it_and_says_what_it_removed(self):
        import socket as s
        for hub in ('127.0.0.1:8132', 'localhost:8132', 'http://LOCALHOST:8151', '[::1]:8132', s.gethostname() + ':8132'):
            with self.subTest(hub=hub):
                node, cfg = self.node(hub)
                out = self.uninstall()
                self.assertFalse(node.exists() or cfg.exists(), out)
                self.assertIn('which was removed too', out)
                self.assertIn(f'Removed the program: {node}', out, "the node's own words are shown")
                self.assertNotIn('still linked', out)

    def test_no_node_no_word_about_one(self):
        self.bin.mkdir(parents=True, exist_ok=True)
        (self.bin / 'switchboard-hub').write_text('x')
        out = self.uninstall()
        self.assertNotIn('switchboard-node', out)
        self.assertIn('Switchboard is removed from this computer', out)

    def test_a_node_too_old_to_remove_itself_is_said_to_be_still_there(self):
        node, cfg = self.node('127.0.0.1:8132')
        node.write_text('#!/bin/sh\necho "usage: switchboard-node pair <hub> <code>" >&2\nexit 2\n')
        out = self.uninstall()
        self.assertTrue(node.exists() and cfg.exists())
        self.assertIn('could not remove itself', out)
        self.assertIn('usage: switchboard-node pair', out)
        self.assertIn('It is still installed', out)


class Command(Scripts):
    """The `switchboard` command with the server laid out by hand."""

    def lay_out(self):
        (self.share / 'app' / 'server').mkdir(parents=True)
        (self.share / 'app' / 'server' / 'server.py').write_text("VERSION = 'here'\n" + GOOD_SERVER)
        (self.share / 'downloads').mkdir()
        (self.share / 'run').mkdir()

    @unittest.skipUnless(sys.platform.startswith('linux'), 'Linux procfs')
    def test_stale_pid_without_ps(self):
        self.lay_out()
        self.shim('ps', '#!/bin/sh\nexit 1\n')
        with subprocess.Popen(['sleep', '60']) as other:
            try:
                (self.share / 'run/server.pid').write_text(str(other.pid))
                code, out = self.run_script(INSTALL / 'switchboard', 'stop')
                self.assertEqual(code, 0, out)
                self.assertIsNone(other.poll())
            finally:
                other.kill()

    def test_a_pid_file_that_now_names_another_program_is_not_believed(self):
        self.lay_out()
        other = subprocess.Popen(['sleep', '300'])
        self.addCleanup(other.wait)
        self.addCleanup(other.kill)
        pidfile = self.share / 'run' / 'server.pid'
        pidfile.write_text(f'{other.pid}\n')
        # stop: the other program is not the server, and is left alone
        code, out = self.run_script(INSTALL / 'switchboard', 'stop')
        self.assertEqual(code, 0, out)
        time.sleep(0.3)
        self.assertIsNone(other.poll(), 'stop killed a program that only had the server\'s old pid')
        self.assertFalse(pidfile.exists())
        # start: the server is not running, whatever the file says
        pidfile.write_text(f'{other.pid}\n')
        code, out = self.run_script(INSTALL / 'switchboard', 'start')
        self.assertEqual(code, 0, out)
        self.assertEqual(self.answer(), 'here')
        self.assertNotEqual(pidfile.read_text().strip(), str(other.pid))
        # and its own pid is believed: a second start leaves it be, stop ends it
        pid = pidfile.read_text()
        self.run_script(INSTALL / 'switchboard', 'start')
        self.assertEqual(pidfile.read_text(), pid)
        self.run_script(INSTALL / 'switchboard', 'stop')
        self.assertIsNone(self.answer(within=0.5))
        self.assertIsNone(other.poll())

    def launchd(self):
        self.shim('uname', UNAME % 'Darwin')
        self.shim('launchctl', LAUNCHCTL)
        agents = self.home / 'Library' / 'LaunchAgents'
        agents.mkdir(parents=True)
        (agents / 'com.switchboard.server.plist').write_text('<plist/>')
        return str(agents / 'com.switchboard.server.plist')

    def calls(self):
        return [l.split() for l in Path(self.env['FAKE_LOG']).read_text().splitlines()]

    def test_a_launch_agent_refused_at_first_is_asked_again(self):
        plist = self.launchd()
        code, out = self.run_script(INSTALL / 'switchboard', 'start', FAKE_REFUSE='3')
        self.assertEqual(code, 0, out)
        uid = os.getuid()
        self.assertEqual(self.calls(), [['bootout', f'gui/{uid}/com.switchboard.server']]
                         + [['bootstrap', f'gui/{uid}', plist]] * 4)
        self.assertNotIn('could not start', out)

    def test_a_launch_agent_refused_for_good_is_started_again_as_it_is(self):
        self.launchd()
        code, out = self.run_script(INSTALL / 'switchboard', 'start', FAKE_REFUSE='99')
        self.assertEqual(code, 0, out)
        calls = self.calls()
        self.assertEqual(len([c for c in calls if c[0] == 'bootstrap']), 20)
        self.assertEqual(calls[-1], ['kickstart', '-k', f'gui/{os.getuid()}/com.switchboard.server'])
        self.assertNotIn('could not start', out)
        # nothing left to try: the reason launchd gave is said
        code, out = self.run_script(INSTALL / 'switchboard', 'start', FAKE_REFUSE='999', FAKE_KICK='3')
        self.assertIn('switchboard: could not start com.switchboard.server: Bootstrap failed: 5', out)


class ServiceFiles(Scripts):
    """A home folder whose name has a space, an ampersand, angle brackets and a percent sign in it."""
    FOLDER = 'R&D 100% <lab>'
    systemctl = LOGGED

    def setUp(self):
        super().setUp()
        self.env['SWITCHBOARD_HUB_PORT'] = '8132'  # (nothing is started here, and the files are read for it)

    def install(self, system, *args, **env):
        self.shim('uname', UNAME % system)
        self.shim('launchctl', LOGGED)
        self.shim('systemctl', self.systemctl)
        self.shim('mv', MV)
        shutil.rmtree(self.tmp / 'kit-1.0.0', ignore_errors=True)
        # Service file fixtures explicitly choose login startup on first install.
        flags = [] if (self.share / 'app').exists() or '--standby' in args or '--no-service' in args else ['--service']
        return self.run_script(self.kit('1.0.0'), '--yes', '--no-setup', '--plain', '--no-start', *flags, *(args or ('--no-hub',)), **env)

    def test_unattended_setup_does_not_opt_in_at_login(self):
        for system, unit in (('Darwin', 'Library/LaunchAgents/com.switchboard.server.plist'),
                             ('Linux', '.config/systemd/user/switchboard.service')):
            with self.subTest(system=system):
                shutil.rmtree(self.share, ignore_errors=True)
                shutil.rmtree(self.home / Path(unit).parent, ignore_errors=True)
                self.shim('uname', UNAME % system)
                self.shim('launchctl', LOGGED)
                self.shim('systemctl', self.systemctl)
                for version in ('1.0.0', '1.0.1'):
                    code, out = self.run_script(self.kit(f'{version}-{system}'), '--yes', '--no-setup', '--plain', '--no-start', '--no-hub')
                    self.assertEqual(code, 0, out)
                    self.assertFalse((self.home / unit).exists())
                    self.assertTrue((self.share / 'no-service').exists())
                # Explicit --service opts in and survives a plain update without flags.
                code, out = self.run_script(self.kit(f'1.0.2-{system}'), '--yes', '--no-setup', '--plain', '--no-start', '--no-hub', '--service')
                self.assertEqual(code, 0, out)
                self.assertTrue((self.home / unit).is_file())
                self.assertFalse((self.share / 'no-service').exists())
                code, out = self.run_script(self.kit(f'1.0.3-{system}'), '--yes', '--no-setup', '--plain', '--no-start', '--no-hub')
                self.assertEqual(code, 0, out)
                self.assertTrue((self.home / unit).is_file())
                self.assertFalse((self.share / 'no-service').exists())
                # Conflicting flags are refused.
                code, out = self.run_script(self.kit(f'1.0.4-{system}'), '--yes', '--no-setup', '--plain', '--no-start', '--no-hub', '--service', '--no-service')
                self.assertNotEqual(code, 0, out)

    def test_a_hub_kept_to_one_address_stays_there(self):
        for system, where in (('Linux', '.config/systemd/user/switchboard-hub.service'), ('Darwin', 'Library/LaunchAgents/com.switchboard.hub.plist')):
            with self.subTest(system=system):
                hub = ('--hub-binary', str(self.shim('hub-A', HUB % 'A')))
                f = self.home / where
                for _ in range(2):
                    shutil.rmtree(self.tmp / 'kit-1.0.0', ignore_errors=True)
                    code, out = self.install(system, *hub)
                    self.assertEqual(code, 0, out)
                    f.write_text(f.read_text().replace('0.0.0.0:8132', '127.0.0.1:8132'))
                shutil.rmtree(self.tmp / 'kit-1.0.0')
                self.install(system, *hub)
                self.assertIn('127.0.0.1:8132', f.read_text())
                self.assertNotIn('0.0.0.0:8132', f.read_text())
        plistlib.loads(f.read_bytes())

    def starts(self):
        return sorted(p.name for d in ('Library/LaunchAgents', '.config/systemd/user') for p in (self.home / d).rglob('*switchboard*'))

    def test_a_standby_keeps_nothing_that_starts_with_the_computer(self):
        hub = ('--hub-binary', str(self.shim('hub-A', HUB % 'A')))
        for system, listen in (('Linux', '.config/systemd/user/switchboard-hub.service'), ('Darwin', 'Library/LaunchAgents/com.switchboard.hub.plist')):
            for flag in ('--standby', '--no-service'):
                with self.subTest(system=system, flag=flag):
                    def go(*args):
                        shutil.rmtree(self.tmp / 'kit-1.0.0', ignore_errors=True)
                        code, out = self.install(system, *hub, *args)
                        self.assertEqual(code, 0, out)
                        return out
                    go()
                    f = self.home / listen
                    f.write_text(f.read_text().replace('0.0.0.0:8132', '127.0.0.1:8132'))
                    if system == 'Linux':  # what `systemctl enable` makes
                        wants = f.parent / 'default.target.wants'
                        wants.mkdir(exist_ok=True)
                        (wants / 'switchboard.service').symlink_to(f.parent / 'switchboard.service')
                    self.assertGreaterEqual(len(self.starts()), 3)
                    Path(self.env['FAKE_LOG']).unlink()
                    self.assertIn('Switchboard no longer starts with this computer.', go(flag))
                    self.assertEqual(self.starts(), [])
                    calls = Path(self.env['FAKE_LOG']).read_text()
                    for p in ('switchboard', 'switchboard-hub', 'switchboard-downloads') if system == 'Linux' else ('server', 'hub', 'downloads'):
                        self.assertRegex(calls, rf'disable --now {p}\n' if system == 'Linux' else rf'bootout gui/\d+/com\.switchboard\.{p}\n')
                    self.assertIn('export SWITCHBOARD_HUB_LISTEN=127.0.0.1:8132\n', (self.share / 'env').read_text())
                    self.assertNotIn('no longer starts', go(flag), 'said once')
                    go(*(['--service'] if flag == '--no-service' else []))  # (--no-service is remembered)
                    self.assertEqual(len(self.starts()), 3)
                    self.assertIn('127.0.0.1:8132', f.read_text(), 'the hub is still kept to one address')
                    shutil.rmtree(self.home / Path(listen).parent)
                    (self.share / 'env').unlink()

    def test_launch_agent_inventory_after_partial_removal_and_retry(self):
        agents = self.home / 'Library/LaunchAgents'
        agents.mkdir(parents=True)
        (agents / 'other.plist').write_bytes(b'unchanged')
        def inventory():
            return {p.name: p.read_bytes() for p in agents.iterdir()}
        original = inventory()
        hub = self.shim('hub-A', HUB % 'A')
        code, out = self.install('Darwin', '--hub-binary', str(hub))
        self.assertEqual(code, 0, out)
        self.assertEqual(len(inventory()), len(original) + 3)
        (agents / 'com.switchboard.hub.plist').unlink()
        for _ in range(2):
            code, out = self.run_script(INSTALL / 'switchboard', 'uninstall', '--yes')
            self.assertEqual(code, 0, out)
            self.assertEqual(inventory(), original, out)

    def test_offline_startup_inventory_after_partial_removal_and_retry(self):
        units = self.home / '.config/systemd/user'
        wants = units / 'default.target.wants'
        wants.mkdir(parents=True)
        other = wants / 'other.service'
        other.symlink_to('../other.service')

        def inventory():
            return {p.relative_to(units): os.readlink(p) if p.is_symlink() else p.read_bytes()
                    for p in units.rglob('*') if p.is_symlink() or p.is_file()}
        original = inventory()
        for command in ('switchboard', 'install-server.sh'):
            with self.subTest(command=command):
                hub = self.shim('hub-A', HUB % 'A')
                code, out = self.install('Linux', '--hub-binary', str(hub))
                self.assertEqual(code, 0, out)
                for name in ('switchboard', 'switchboard-hub', 'switchboard-downloads'):
                    unit = units / (name + '.service')
                    self.assertTrue(unit.is_file(), unit)
                    (wants / unit.name).symlink_to(unit if name == 'switchboard' else '../' + unit.name)
                (units / 'switchboard-downloads.service').unlink()
                self.shim('systemctl', '#!/bin/sh\nexit 1\n')
                args = ('uninstall', '--yes') if command == 'switchboard' else ('--uninstall', '--yes', '--plain')
                for _ in range(2):
                    code, out = self.run_script(INSTALL / command, *args)
                    self.assertEqual(code, 0, out)
                    self.assertEqual(inventory(), original, out)

    def test_a_standby_that_fails_leaves_the_services(self):
        self.install('Linux')
        before = self.starts()
        shutil.rmtree(self.tmp / 'kit-1.0.0')
        # a folder with something in it is in the way of the last one
        (self.share / 'run' / 'services-off' / 'switchboard-downloads.service' / 'switchboard-downloads.service').mkdir(parents=True)
        code, out = self.install('Linux', '--no-hub', '--standby')
        self.assertEqual(code, 1, out)
        self.assertIn('could not turn off', out)
        self.assertEqual(self.starts(), before)
        self.assertNotIn('--user restart', Path(self.env['FAKE_LOG']).read_text(), 'it was not running, so it is not started')

    def test_a_hub_that_was_going_starts_with_the_computer_again_wherever_it_stopped(self):
        hub = ('--hub-binary', str(self.shim('hub-A', HUB % 'A')))
        off = '*disable --now switchboard-hub'
        cases = [(('--no-hub',), dict(STOP_AT=off)),
                 (('--no-hub',), dict(STOP_AT='*switchboard-hub.service *switchboard-hub.service.old')),
                 (('--no-hub',), dict(FAIL_AT='*switchboard-hub.service *switchboard-hub.service.old'))]
        for flag in ('--standby', '--no-service'):
            cases += [((flag, '--no-hub'), dict(STOP_AT=off)),
                      ((flag, '--no-hub'), dict(STOP_AT='*switchboard-hub.service *services-off/switchboard-hub.service')),
                      ((flag, '--no-hub'), dict(STOP_AT='*disable --now switchboard-downloads')),
                      ((flag, '--no-hub'), dict(FAIL_AT='*switchboard-hub.service *services-off/switchboard-hub.service')),
                      ((flag, '--no-hub'), dict(FAIL_AT='*switchboard-downloads.service *services-off/switchboard-downloads.service'))]
        units, self.systemctl = self.home / '.config/systemd/user', SYSTEMCTL
        old = self.share / 'run' / 'services-off' / 'switchboard-hub.service'
        for args, env in cases:
            with self.subTest(args=args, **env):
                self.assertEqual(self.install('Linux', *hub)[0], 0)
                old.parent.mkdir(parents=True, exist_ok=True)
                old.write_text('from an older run')  # (it must not take the place of the real one)
                was = {p.relative_to(units): p.read_text() for p in units.rglob('*.service')}
                self.assertEqual(len(was), 6)  # three, each with its link
                code, out = self.install('Linux', *args, **env)
                self.assertNotEqual(code, 0, out)
                self.assertIn('put back', out)
                self.assertEqual({p.relative_to(units): p.read_text() for p in units.rglob('*.service') if p.exists()}, was)
                self.assertTrue((self.bin / 'switchboard-hub').is_file())
                self.assertEqual([p.name for p in units.iterdir() if p.name.endswith('.old')], [])

    def test_no_service_that_fails_is_not_remembered(self):
        self.install('Linux')
        before = self.starts()
        shutil.rmtree(self.tmp / 'kit-1.0.0')
        (self.share / 'run' / 'services-off' / 'switchboard-downloads.service' / 'switchboard-downloads.service').mkdir(parents=True)
        code, out = self.install('Linux', '--no-hub', '--no-service')
        self.assertEqual(code, 1, out)
        self.assertEqual(self.starts(), before)
        self.assertFalse((self.share / 'no-service').exists(), 'the next update would turn the services off')

    def test_a_standby_that_fails_starts_the_server_that_was_running(self):
        self.install('Linux', '--hub-binary', str(self.shim('hub-A', HUB % 'A')))
        shutil.rmtree(self.tmp / 'kit-1.0.0')
        (self.share / 'run' / 'services-off' / 'switchboard-downloads.service' / 'switchboard-downloads.service').mkdir(parents=True)
        up = type('Up', (http.server.BaseHTTPRequestHandler,), {'do_GET': lambda r: (r.send_response(200), r.end_headers()), 'log_message': lambda *a: None})
        s = http.server.HTTPServer(('127.0.0.1', self.port), up)  # the server that is here
        threading.Thread(target=s.serve_forever, daemon=True).start()
        self.addCleanup(lambda: (s.shutdown(), s.server_close()))
        Path(self.env['FAKE_LOG']).unlink()
        code, out = self.install('Linux', '--no-hub', '--standby')
        self.assertEqual(code, 1, out)
        calls = Path(self.env['FAKE_LOG']).read_text()
        self.assertIn('--user restart switchboard\n', calls.split('--user stop switchboard\n')[-1], calls)
        self.assertTrue((self.bin / 'switchboard-hub').is_file(), 'with the hub it had')
        self.assertIn('switchboard-hub.service', self.starts())

    def test_launch_agents_read_back_as_written(self):
        code, out = self.install('Darwin')
        self.assertEqual(code, 0, out)
        with open(self.home / 'Library/LaunchAgents/com.switchboard.server.plist', 'rb') as f:
            p = plistlib.load(f)
        app = str(self.share / 'app')
        self.assertEqual(p['ProgramArguments'], [str(self.fake / 'python3'), '-u', f'{app}/server/server.py'])
        self.assertEqual(p['WorkingDirectory'], app)
        self.assertEqual(p['StandardOutPath'], str(self.home / 'Library/Logs/Switchboard/server.log'))
        self.assertTrue(p['EnvironmentVariables']['PATH'].startswith(f'{self.bin}:'))
        with open(self.home / 'Library/LaunchAgents/com.switchboard.downloads.plist', 'rb') as f:
            self.assertEqual(plistlib.load(f)['ProgramArguments'][-1], str(self.share / 'downloads'))

    def test_starting_at_login_is_said_and_no_service_turns_it_off_for_good(self):
        def go(version, *args):
            for name, text in (('uname', UNAME % 'Darwin'), ('launchctl', LOGGED), ('systemctl', LOGGED)):
                self.shim(name, text)
            code, out = self.run_script(self.kit(version), '--yes', '--no-setup', '--plain', '--no-hub', *args,
                                        SWITCHBOARD_INSTALL_WAIT='1' if '--service' in args else '20')
            # The login managers are fakes. Plain mode starts a real test server.
            if '--service' not in args:
                self.assertEqual(code, 0, out)
            return out
        agents = self.home / 'Library/LaunchAgents'
        out = go('1.0.0', '--service')  # (launchctl is a stand-in, so nothing answers and the script stops there)
        self.assertLess(out.index('The server starts when you log in'), out.index('== Running it (launchd)'))
        self.assertIn('install again with --no-service', out)
        self.assertEqual(len(list(agents.glob('*.plist'))), 2)
        for version, args in (('2.0.0', ['--no-service']), ('3.0.0', [])):  # and an update, which passes no flag
            out = go(version, *args)
            self.assertEqual(list(agents.glob('*.plist')), [])
            self.assertIn('== Running it (plain)', out)
            self.assertNotIn('The server starts when you log in', out)
            self.assertEqual(out.count("The server doesn't start by itself."), 2, 'before it and in the last lines')
        go('4.0.0', '--service')
        self.assertEqual(len(list(agents.glob('*.plist'))), 2)

    def test_a_hub_kept_to_one_address_stays_there_when_what_starts_it_changes(self):
        port = self.env['SWITCHBOARD_HUB_PORT'] = str(free_port())  # (here the hub is started)
        for system, where, line in (('Darwin', 'Library/LaunchAgents/com.switchboard.hub.plist', f'<string>127.0.0.1:{port}</string>'),
                                    ('Linux', '.config/systemd/user/switchboard-hub.service', f'SWITCHBOARD_HUB_LISTEN=127.0.0.1:{port}')):
            def go(version, *args):
                for name, text in (('uname', UNAME % system), ('launchctl', LOGGED), ('systemctl', LOGGED)):
                    self.shim(name, text)
                # Allow the plain server to answer before testing the saved address.
                code, out = self.run_script(self.kit(f'{version}-{system}'), '--yes', '--no-setup', '--plain', '--hub-binary',
                                            str(self.shim('hub-A', HUB % 'A')), *args,
                                            SWITCHBOARD_INSTALL_WAIT='20' if '--no-service' in args else '1')
                if '--no-service' in args:
                    self.assertEqual(code, 0, out)
                return out
            unit, env = self.home / where, self.share / 'env'
            go('1.0.0', '--service')
            self.assertIn(f'0.0.0.0:{port}', unit.read_text())
            unit.write_text(unit.read_text().replace(f'0.0.0.0:{port}', f'127.0.0.1:{port}'))
            go('2.0.0', '--no-service')
            self.assertFalse(unit.exists())
            self.assertIn(f'export SWITCHBOARD_HUB_LISTEN=127.0.0.1:{port}\n', env.read_text())
            go('3.0.0', '--service')
            self.assertIn(line, unit.read_text(), system)
            env.unlink()

    def test_systemd_units_quote_each_word(self):
        code, out = self.install('Linux')
        self.assertEqual(code, 0, out)
        unit = (self.home / '.config/systemd/user/switchboard.service').read_text()
        app = str(self.share / 'app').replace('%', '%%')
        py = str(self.fake / 'python3').replace('%', '%%')
        self.assertIn(f'\nExecStart="{py}" "-u" "{app}/server/server.py"\n', unit)
        self.assertIn(f'\nWorkingDirectory={app}\n', unit)
        cfg = str(self.home / '.config' / 'switchboard').replace('%', '%%')
        self.assertIn(f'\nEnvironmentFile=-{cfg}/server.env\n', unit)
        self.assertIn('100%% <lab>', unit)
        self.assertNotIn('100% ', unit)


class Checksums(Scripts):
    def agent(self, sums):
        """install-agent.sh with a local sb.py against a server whose SHA256SUMS is `sums` (None: it has none)."""
        dl = self.tmp / 'dl'
        dl.mkdir(exist_ok=True)
        self.shim('curl', CURL)
        sb = self.tmp / 'sb.py'
        sb.write_text('print("agent set up")\n')
        if sums is not None:
            (dl / 'SHA256SUMS').write_text(sums.replace('SB', hashlib.sha256(sb.read_bytes()).hexdigest()))
        code, out = self.run_script(INSTALL / 'install-agent.sh', '--server', '10.0.0.5', '--sb', str(sb), FAKE_DL=str(dl))
        return code, out, (self.home / '.claude' / 'switchboard' / 'sb.py').exists()

    def test_helper_alone_does_not_claim_pairing_or_require_claude(self):
        code, out, there = self.agent('SB  sb.py\n')
        self.assertEqual((code, there), (0, True), out)
        self.assertIn('Existing links are unchanged', out)
        self.assertNotIn('shows up in Switchboard', out)
        self.assertNotIn('install it too', out)

    def test_missing_helper_argument_names_the_flag(self):
        code, out = self.run_script(INSTALL / 'install-agent.sh', '--server')
        self.assertEqual(code, 2)
        self.assertIn('--server needs a value', out)

    def test_a_list_without_the_file_does_not_vouch_for_it(self):
        code, out, there = self.agent('0' * 64 + '  switchboard-node-linux\n')
        self.assertEqual(code, 1, out)
        self.assertIn("(the server's SHA256SUMS has no line for sb.py)", out)
        self.assertIn('did not match its checksum; nothing was changed.', out)
        self.assertFalse(there)

    def test_a_wrong_line_fails_and_a_right_one_installs(self):
        code, out, there = self.agent('0' * 64 + '  sb.py\n')
        self.assertEqual((code, there), (1, False), out)
        code, out, there = self.agent('SB  sb.py\n')
        self.assertEqual((code, there), (0, True), out)

    def test_a_server_with_no_list_is_said_and_allowed(self):
        code, out, there = self.agent(None)
        self.assertEqual((code, there), (0, True), out)
        self.assertIn('(no SHA256SUMS on the server; not checked)', out)

    def test_download_is_announced_before_curl_runs(self):
        self.shim('curl', '#!/bin/sh\necho fetching\nexit 1\n')
        code, out = self.run_script(INSTALL / 'get-server.sh', '--kit', 'https://example.invalid/kit', '--plain')
        self.assertEqual(code, 1, out)
        self.assertLess(out.index('Downloading the server kit'), out.index('fetching'))

    def test_an_empty_sha256_next_to_a_kit_is_a_failed_check(self):
        kit = self.tmp / 'kit.tar.gz'
        kit.write_bytes(b'not a kit')
        Path(f'{kit}.sha256').write_text('')
        code, out = self.run_script(INSTALL / 'get-server.sh', '--kit', str(kit), '--plain')
        self.assertEqual(code, 1, out)
        self.assertIn('get-server.sh: the .sha256 next to the kit has no SHA-256 in it. Nothing was installed.', out)
        # with none next to it, that is said and the kit goes on to be unpacked (and this one is not a kit)
        os.remove(f'{kit}.sha256')
        code, out = self.run_script(INSTALL / 'get-server.sh', '--kit', str(kit), '--plain')
        self.assertIn('No SHA-256 to check it against', out)
        self.assertIn('the kit did not unpack', out)
        self.assertFalse(self.share.exists())


@unittest.skipIf(temproot.cannot(), temproot.cannot())
class Leftovers(Installs):
    def test_nothing_of_a_box_runs_on_after_its_test(self):
        code, out = self.install('1.0.0', '--hub-binary', self.hub('A'))
        self.assertEqual(code, 0, out)
        box = lambda: [p for p in temproot._others() if temproot._env(p).get(temproot.BOX) == str(self.tmp.parent)]
        self.assertGreaterEqual(len(box()), 2, 'the server and the hub have the mark')
        for f in (self.share / 'run').glob('*.pid'):
            f.unlink()  # as when the test ended before the script wrote it
        self.cleanup()
        self.assertEqual(box(), [])


class Why(Scripts):
    def test_a_failure_says_what_it_can_and_keeps_what_the_installer_said(self):
        s = socket.create_server(('127.0.0.1', self.port))  # another program has the port, and it doesn't speak HTTP
        self.addCleanup(s.close)

        def talk():
            while True:
                try:
                    c = s.accept()[0]
                    c.recv(100)
                    c.sendall(b'hello\r\n')
                    c.close()
                except OSError:
                    return
        threading.Thread(target=talk, daemon=True).start()
        script = self.tmp / 'fails.sh'
        script.write_text('echo "the server did not start. See: switchboard logs"\nexit 1\n')
        for wrong in (None, 'raises'):
            if wrong:
                self.why = lambda: Path(self.tmp / 'gone.pid').read_text()
            code, out = self.run_script(script, SWITCHBOARD_INSTALL_WAIT='20')
            self.assertEqual(code, 1)
            self.assertIn('the server did not start. See: switchboard logs', out)
            self.assertIn('(why: FileNotFoundError' if wrong else f'--- port {self.port}', out)
            self.assertEqual('answers now: BadStatusLine' in out, not wrong)


if __name__ == '__main__':
    unittest.main()
