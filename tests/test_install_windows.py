"""scripts/install/install-server.ps1, run for real by PowerShell on Linux or a Mac, in a throwaway folder whose name has
letters outside plain English in it. Skipped where there is no pwsh (or SB_TEST_PWSH, the path of one).

What only Windows has is a stand-in: schtasks, tar.exe, and `powershell -File switchboard.ps1`, which starts the server
the way Windows Script Host and cmd would, from the paths in SwitchboardServer.vbs. switchboard.ps1 itself is not run
here, and neither is Windows: file locks, code pages and logon tasks need a real PC."""
import hashlib, json, os, re, shutil, signal, socket, subprocess, sys, tempfile, time, unittest, urllib.request
from pathlib import Path
from tests.helpers import free_port

ROOT = Path(__file__).resolve().parents[1]
INSTALL = ROOT / 'scripts' / 'install'
PWSH = os.environ.get('SB_TEST_PWSH') or shutil.which('pwsh')

SERVER = '''import http.server, os, socket, threading
def alive(pid):
    try:
        os.kill(pid, 0)
        return True
    except ProcessLookupError:
        return False
owner = %d
def watch_owner():
    while alive(owner):
        threading.Event().wait(1)
    os._exit(0)
threading.Thread(target=watch_owner, daemon=True).start()
socket.getfqdn = lambda *a: ""  # (http.server looks up a name before it listens, which can take long)
class H(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200)
        self.end_headers()
        self.wfile.write(VERSION.encode())
    def log_message(self, *a):
        pass
server = http.server.HTTPServer(('127.0.0.1', int(os.environ['SWITCHBOARD_PORT'])), H)
ready = int(os.environ['FAKE_READY'])
os.write(ready, b'1')
os.close(ready)
server.serve_forever()
''' % os.getpid()
BAD = 'raise SystemExit(3)\n'

# `powershell -NoProfile -ExecutionPolicy Bypass -File <switchboard.ps1> <verb>`
CONTROL = r'''#!%(python)s
import fcntl, os, re, select, signal, subprocess, sys
from pathlib import Path
ctl = Path(sys.argv[sys.argv.index('-File') + 1])
verb, base = sys.argv[sys.argv.index('-File') + 2], ctl.parent
if verb == 'stop':
    Path(os.environ['FAKE_LOG'] + '.stopctl').write_text(str(ctl))
    base = Path(os.environ.get('SWITCHBOARD_BASE') or Path(os.environ['LOCALAPPDATA']) / 'Switchboard')
with open(os.environ['FAKE_LOG'], 'a') as f:
    f.write('ctl ' + verb + '\n')
pid = Path(os.environ['FAKE_LOG'] + '.pid')
lease = Path(os.environ['FAKE_LOG'] + '.server-lock')
def stop():
    if pid.exists():
        try:
            os.kill(int(pid.read_text()), signal.SIGKILL)
        except OSError:
            pass
        # SIGKILL is asynchronous. Wait for our child's descriptors to close before restarting.
        with lease.open('a') as held:
            fcntl.flock(held, fcntl.LOCK_EX)
        pid.unlink()
def start():
    raw = (base / 'SwitchboardServer.vbs').read_bytes()
    text = raw.decode('utf-16') if raw[:2] == b'\xff\xfe' else raw.decode('ascii')
    line = text.split('.Run "', 1)[1].rsplit('", 0', 1)[0].replace('""', '"').replace('\\', '/')
    folder, py, script = re.search(r'cd /d "([^"]+)".*&& "([^"]+)" -u "([^"]+)"', line).groups()
    if not all(os.path.exists(p) for p in (folder, py, script)):
        sys.exit('The system cannot find the path specified.')
    with lease.open('a') as held:
        fcntl.flock(held, fcntl.LOCK_EX | fcntl.LOCK_NB)
        # Wait for bind or early exit. An intentionally broken server closes the pipe immediately.
        rd, wr = os.pipe()
        try:
            with open(os.environ['FAKE_LOG'] + '.startup', 'ab') as errors:
                p = subprocess.Popen([sys.executable, script], cwd=folder, pass_fds=(held.fileno(), wr),
                                     env=dict(os.environ, FAKE_READY=str(wr)), stdin=subprocess.DEVNULL,
                                     stdout=subprocess.DEVNULL, stderr=errors)
            os.close(wr)
            wr = None
            if not select.select([rd], [], [], 60)[0]:
                p.kill()
                p.wait()
                sys.exit('Test server never signalled readiness.')
            if not os.read(rd, 1):
                p.wait(timeout=10)
                return  # the launcher succeeds even if the server immediately exits
            pid.write_text(str(p.pid))
        finally:
            os.close(rd)
            if wr is not None:
                os.close(wr)
if verb in ('stop', 'restart'):
    stop()
if verb == 'stop' and os.environ.get('FAKE_AT_STOP') and not Path(os.environ['FAKE_LOG'] + '.once').exists():
    Path(os.environ['FAKE_LOG'] + '.once').write_text('')
    subprocess.run(['bash', '-c', os.environ['FAKE_AT_STOP']], cwd=base, check=True)
if verb in ('start', 'restart'):
    start()
'''
SCHTASKS = r'''#!/bin/sh
echo "schtasks $*" >> "$FAKE_LOG"
case "$*" in *"/Create"*"/TN ${FAKE_NO_TASK:-none} "*) exit 1 ;; esac
verb=$1; xml=""; want_xml=0
while [ $# -gt 0 ]; do
  case "$1" in
    /TN) name=$2; shift ;;
    /XML) if [ "$verb" = /Create ]; then xml=$2; shift; else want_xml=1; fi ;;
  esac
  shift
done
d="$(dirname "$0")/../tasks"; mkdir -p "$d"
case "$verb" in
  /Create) if [ -n "$xml" ] && [ -f "$xml" ]; then cp "$xml" "$d/$name"; else touch "$d/$name"; fi ;;
  /Query) [ -z "$FAKE_NO_QUERY" ] || { echo "ERROR: Access is denied." >&2; exit 1; }
          [ -e "$d/$name" ] || { echo "ERROR: The system cannot find the file specified." >&2; exit 1; }
          [ "$want_xml" = 0 ] || cat "$d/$name" ;;
  /Delete) [ -e "$d/$name" ] && [ "$name" != "${FAKE_KEEP_TASK:-}" ] || { echo "ERROR: Access is denied." >&2; exit 1; }
           rm "${d:?}/${name:?}" ;;
esac
exit 0
'''

# The list of processes, which only Windows has: what procs.json says, for the names a filter asks for.
CIM = r'''function Get-CimInstance([string]$Class, [string]$Filter) {
    Get-Content -Raw "$env:FAKE_LOG.procs" -ErrorAction SilentlyContinue | ConvertFrom-Json |
        ForEach-Object { $_ } | Where-Object { $Filter -like "*Name = '$($_.Name)'*" }
}
'''


class Encodings(unittest.TestCase):
    """Read, not run, so this part runs everywhere."""

    def test_receipt_commands_return_before_normal_desktop_startup(self):
        source = (ROOT / 'native/crates/sb-desktop/src/main.rs').read_text(encoding='utf-8')
        early = source.split('fn main() {', 1)[1].split('term::local::interrupt_helper()', 1)[0]
        check, seal = early.split('Some("--setup-receipt") =>')
        self.assertIn('Some("--setup-check") =>', check)
        self.assertIn('SB_FIRST_HOME', check)
        self.assertIn('return;', check)
        self.assertIn('SB_RECEIPT ', seal)
        self.assertIn('return;', seal.split('_ => {}')[0])

    def test_install_lock_covers_review_and_receipt(self):
        text = (INSTALL / 'install-server.ps1').read_text(encoding='ascii')
        lock = 'switchboard-server-install.lock'
        rust = (ROOT / 'native/crates/sb-core/src/hostsetup/rollback.rs').read_text()
        self.assertIn('Temp/' + lock, rust)
        self.assertIn("Join-Path $env:LOCALAPPDATA 'Temp'", text)
        steps = [lock, '[IO.FileShare]::None', '$HereBefore =', '--setup-check',
                 "SetAside 'python.txt'", '--setup-receipt', '} finally {\n    if ($InstallLock) { $InstallLock.Dispose() }']
        positions = [text.index(step) for step in steps]
        self.assertEqual(positions, sorted(positions))

    def test_no_path_is_written_as_plain_ascii(self):
        plain = ("(Join-Path $new '.pin')", "\\SHA256SUMS')", 'Set-Content -Path $ByHandNote ')  # these hold no path
        for name in ('install-server.ps1', 'switchboard.ps1', 'install-agent.ps1'):
            text = (INSTALL / name).read_text(encoding='utf-8')
            text.encode('ascii')  # Windows PowerShell reads a script with no mark at its start as the PC's code page
            for line in text.splitlines():
                if 'Set-Content' in line and not any(p in line for p in plain):
                    self.assertIn('-Encoding unicode', line, name)
                self.assertNotIn('print(sys.executable)', line, 'a path read through a pipe')

    def test_windows_start_skips_running_parts_and_setup_uses_port(self):
        ctl = (INSTALL / 'switchboard.ps1').read_text(encoding='utf-8')
        self.assertIn('Part-Running', ctl)
        self.assertIn('-not (Part-Running $t $running)', ctl)
        inst = (INSTALL / 'install-server.ps1').read_text(encoding='utf-8')
        self.assertNotIn("& $Py (Join-Path $App 'install\\setup.py')\n", inst)
        self.assertIn("& $Py (Join-Path $App 'install\\setup.py') --server \"http://127.0.0.1:$Port\"", inst)
        sys.path.insert(0, str(ROOT / 'server'))
        import downloads
        self.assertEqual(downloads.Server.allow_reuse_address, os.name != 'nt')

    def test_noted_port_wins_and_stop_server_matches_dns_sd_by_parent(self):
        inst = (INSTALL / 'install-server.ps1').read_text(encoding='utf-8')
        self.assertIn('$OurPorts = if ($NotedPort) { @($NotedPort) } elseif ($env:SWITCHBOARD_PORT) { @($env:SWITCHBOARD_PORT) } else { @() }', inst)
        self.assertIn('$d.ParentProcessId -eq $_.ProcessId', inst)
        self.assertIn('$d.CreationDate -gt $_.CreationDate', inst)

    def test_windows_login_choice_survives_update_and_tolerates_omitted_enabled(self):
        inst = (INSTALL / 'install-server.ps1').read_text(encoding='utf-8')
        self.assertIn("if ($Logon -and ($NoLogon -or $NoTasks))", inst)
        self.assertIn("Join-Path $Base 'old\\app'", inst)
        self.assertIn("if ($trig) { $PrevNoLogon = ($trig.Enabled -ieq 'false') }", inst)
        self.assertIn("$NoLogon = $PrevNoLogon", inst)


@unittest.skipUnless(PWSH and os.name != 'nt', 'needs pwsh, on Linux or a Mac')
class Windows(unittest.TestCase):
    USER = 'José 山田'

    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix='sb-win-')).resolve()
        self.home = self.tmp / self.USER
        self.base = self.home / 'AppData' / 'Local' / 'Switchboard'
        self.fake = self.tmp / 'bin'
        self.base.parent.mkdir(parents=True)
        self.fake.mkdir()
        self.log = self.tmp / 'calls.log'
        for name, text in (('powershell', CONTROL % {'python': sys.executable}), ('schtasks', SCHTASKS), ('ssh', '#!/bin/sh\n'),
                           ('tar.exe', '#!/bin/sh\nexec tar "$@"\n'), ('python', f'#!/bin/sh\nexec "{sys.executable}" "$@"\n')):
            (self.fake / name).write_text(text)
            (self.fake / name).chmod(0o755)
        cim = self.home / '.local' / 'share' / 'powershell' / 'Modules' / 'CimCmdlets'
        cim.mkdir(parents=True)
        (cim / 'CimCmdlets.psm1').write_text(CIM)
        self.port = free_port(lease=self.addCleanup)
        self.env = dict(HOME=str(self.home), LOCALAPPDATA=str(self.base.parent), PATH=f'{self.fake}:/usr/bin:/bin', LANG='C.UTF-8',
                        SWITCHBOARD_PORT=str(self.port), SWITCHBOARD_DOWNLOADS_PORT=str(free_port(lease=self.addCleanup)),
                        SWITCHBOARD_HUB_PORT=str(free_port(lease=self.addCleanup)), FAKE_LOG=str(self.log),
                        DOTNET_SYSTEM_GLOBALIZATION_INVARIANT='1', POWERSHELL_TELEMETRY_OPTOUT='1')
        self.addCleanup(self.cleanup)

    def cleanup(self):
        try:
            os.kill(int(Path(f'{self.log}.pid').read_text()), signal.SIGKILL)
        except (OSError, ValueError):
            pass
        subprocess.run(['chmod', '-R', 'u+rwx', str(self.tmp)])
        shutil.rmtree(self.tmp, ignore_errors=True)

    def kit(self, version, server=SERVER, python=True):
        d = self.tmp / f'kit-{version}'
        shutil.rmtree(d, ignore_errors=True)
        for sub in ('server', 'agent', 'scripts/install', 'native/dist', 'python/tree/python'):
            (d / sub).mkdir(parents=True)
        (d / 'server' / 'server.py').write_text(f'VERSION = {version!r}\n' + server)
        for f in ('ports.py', 'durable.py'):
            shutil.copy(ROOT / 'server' / f, d / 'server' / f)
        (d / 'agent' / 'sb.py').write_text('# the agent\n')
        (d / 'VERSION').write_text(f'{version} (abc1234)\n')
        for f in ('switchboard-hub.exe', 'switchboard-node.exe'):
            (d / 'native' / 'dist' / f).write_text(f'{f} {version}')
        for f in ('install-server.ps1', 'switchboard.ps1', 'setup.py', 'install-agent.sh', 'install-agent.ps1'):
            shutil.copy(INSTALL / f, d / 'scripts' / 'install' / f)
        with open(d / 'scripts' / 'install' / 'switchboard.ps1', 'a') as f:
            f.write(f'# {version}\n')
        if python:
            exe = d / 'python' / 'tree' / 'python' / 'python.exe'
            exe.write_text(f'#!/bin/sh\n# {version}\nexec "{sys.executable}" "$@"\n')
            exe.chmod(0o755)
            arc = d / 'python' / 'python-windows-x86_64.tar.gz'
            subprocess.run(['tar', '-czf', str(arc), '-C', str(d / 'python' / 'tree'), 'python'], check=True)
            (d / 'python' / 'SHA256SUMS').write_text(f'{hashlib.sha256(arc.read_bytes()).hexdigest()}  {arc.name}\n')
        return d

    def install(self, kit, *args, link=False, **env):
        for f in (self.log, Path(f'{self.log}.once'), Path(f'{self.log}.startup')):
            f.unlink(missing_ok=True)
        r = subprocess.run([PWSH, '-NoProfile', '-File', str(kit / 'scripts/install/install-server.ps1'), '-NoSetup', *([] if link else ['-NoLink']), *args],
                           env={k: v for k, v in dict(self.env, **env).items() if v is not None}, cwd=str(self.tmp),
                           stdin=subprocess.DEVNULL, capture_output=True, timeout=180)
        diagnostic = Path(f'{self.log}.startup')
        if r.returncode and diagnostic.exists() and diagnostic.stat().st_size:
            r.stderr += b'\nTest server startup: ' + diagnostic.read_bytes()[-1200:]
        return r.returncode, re.sub(r'\x1b\[[0-9;]*m', '', (r.stdout + r.stderr).decode('utf-8', 'replace'))

    def answer(self, within=30):
        end = time.monotonic() + within
        while True:
            try:
                with urllib.request.urlopen(f'http://127.0.0.1:{self.port}/', timeout=2) as r:
                    return r.read().decode()
            except OSError:
                if time.monotonic() > end:
                    return None
                time.sleep(0.1)

    def announcers(self):
        """Apple's dns-sd as our server leaves it running, then others like it that are not ours."""
        rows, ps = [], []
        for name, line in (('dns-sd.exe', f'"C:\\Windows\\System32\\dns-sd.exe" -R "Switchboard on pc" _switchboard._tcp local {self.port} url=http://192.0.2.5'),
                           ('dns-sd.exe', 'dns-sd.exe -R x _switchboard._tcp local 1 url=http://192.0.2.5'),  # a second server here
                           ('dns-sd.exe', f'dns-sd.exe -R x _http._tcp local {self.port} url=http://192.0.2.5'),
                           ('dns-sd.exe', 'dns-sd.exe -B _switchboard._tcp'),
                           ('mDNSResponder.exe', f'mDNSResponder.exe _switchboard._tcp local {self.port} url=x')):
            p = subprocess.Popen(['sleep', '600'])
            self.addCleanup(lambda p=p: (p.kill(), p.wait()))
            ps.append(p)
            rows.append({'Name': name, 'CommandLine': line, 'ProcessId': p.pid, 'ExecutablePath': None})
        Path(f'{self.log}.procs').write_text(json.dumps(rows))
        return ps

    def only_ours_ended(self, ps):
        ps[0].wait(5)
        self.assertEqual([p.poll() for p in ps[1:]], [None] * 4)

    def calls(self):
        return self.log.read_text().splitlines() if self.log.exists() else []

    def files(self):
        """Everything in the server's folder but its logs, with what is in it."""
        return {str(p.relative_to(self.base)): p.read_bytes() for p in sorted(self.base.rglob('*')) if p.is_file() and '/logs/' not in str(p)}

    def installed(self, version='1.0.0', **kw):
        code, out = self.install(self.kit(version, **kw))
        self.assertEqual(code, 0, out)
        self.assertEqual(self.answer(), version)
        return out


class Names(Windows):
    def test_receipt_waits_for_output(self):
        tool = self.fake / 'desktop app'
        tool.write_text("""#!/bin/sh
sleep 0.1
case "$1" in
  --setup-check) echo SB_FIRST_HOME ;;
  --setup-receipt) echo 'SB_RECEIPT []' ;;
esac
""")
        tool.chmod(0o755)
        code, out = self.install(self.kit('1.0.0'), '-NoTasks', SB_DESKTOP_RECEIPT=str(tool), SB_DESKTOP_RECEIPT_VERSION='4')
        self.assertEqual(code, 0, out)
        self.assertIn('SB_RECEIPT []', out)

    def test_unavailable_lock_skips_the_receipt_only(self):
        (self.base.parent / 'Temp').write_text('not a folder')
        code, out = self.install(self.kit('1.0.0'), SB_DESKTOP_RECEIPT='/bin/false', SB_DESKTOP_RECEIPT_VERSION='4')
        self.assertEqual(code, 0, out)
        self.assertIn('Undo is unavailable. Could not lock setup.', out)
        self.assertEqual(self.answer(), '1.0.0')

    def test_older_desktop_is_not_started(self):
        tool = self.fake / 'desktop'
        tool.write_text('#!/bin/sh\ntouch "$HOME/launched"\n')
        tool.chmod(0o755)
        code, out = self.install(self.kit('1.0.0'), SB_DESKTOP_RECEIPT=str(tool))
        self.assertEqual(code, 0, out)
        self.assertFalse((self.home / 'launched').exists())

    def test_a_first_install_starts_and_leaves_nothing_behind(self):
        out = self.installed()
        self.assertIn('Switchboard 1.0.0 is running now.', out)
        self.assertEqual({p.name for p in self.base.iterdir()},
                         {'app', 'python', 'downloads', 'logs', 'switchboard-hub.exe', 'switchboard.ps1', 'python.txt',
                          'SwitchboardServer.vbs', 'SwitchboardHub.vbs', 'SwitchboardDownloads.vbs'})
        for part in ('Server', 'Hub', 'Downloads'):
            text = (self.base / f'Switchboard{part}.vbs').read_bytes()
            self.assertEqual(text[:2], b'\xff\xfe')
            self.assertIn(self.USER, text.decode('utf-16'))
        self.assertEqual((self.base / 'python.txt').read_text('utf-16').strip().replace('\\', '/'), str(self.base / 'python' / 'python.exe'))

    def test_this_pcs_own_python_in_that_folder_is_found(self):
        here = self.home / 'Python'
        here.mkdir()
        (here / 'python').symlink_to(sys.executable)
        code, out = self.install(self.kit('1.0.0', python=False), PATH=f'{here}:{self.env["PATH"]}')
        self.assertEqual(code, 0, out)
        self.assertEqual((self.base / 'python.txt').read_text('utf-16').strip(), str(here / 'python'))

    def test_an_update_writes_the_old_files_again(self):
        self.installed()
        for f in ('python.txt', 'SwitchboardServer.vbs', 'SwitchboardHub.vbs', 'SwitchboardDownloads.vbs'):  # as before: ? for each letter
            p = self.base / f
            p.write_bytes(p.read_text('utf-16').encode('ascii', 'replace'))
        (self.base / 'SwitchboardNode.vbs').write_text('cd /d "Jos?"')
        self.installed('2.0.0')
        for f in ('python.txt', 'SwitchboardServer.vbs', 'SwitchboardNode.vbs'):
            self.assertIn(self.USER, (self.base / f).read_text('utf-16'))


class FailedUpdate(Windows):
    """Whatever fails, the server from before is there again, whole, and running."""

    def test_incomplete_rollback_list_leaves_the_running_server_alone(self):
        self.installed()
        before = self.files()
        kit = self.kit('2.0.0')
        script = kit / 'scripts/install/install-server.ps1'
        source = script.read_text()
        # Simulate a disk filling while PowerShell writes the inventory.
        write = 'Set-Content -LiteralPath "$HadList.new" -Encoding unicode -Value $had'
        self.assertIn(write, source)
        script.write_text(source.replace(write, write.replace('$had', "'app'") + "; throw 'disk full'"))
        code, out = self.install(kit)
        self.assertEqual(code, 1, out)
        self.assertIn('disk full', out)
        self.assertEqual((self.answer(), self.files()), ('1.0.0', before))

    def test_cannot_retire_rollback_list_before_cleanup(self):
        self.installed()
        before = self.files()
        kit = self.kit('2.0.0')
        script = kit / 'scripts/install/install-server.ps1'
        source = script.read_text()
        # Fail just the first deletion. PutBack can still read and retire the list.
        retire = 'Remove-Item -LiteralPath $HadList -Force -ErrorAction'
        self.assertIn(retire, source)
        script.write_text(source.replace(retire, retire.replace('$HadList', '"$HadList.missing"'), 1))
        code, out = self.install(kit)
        self.assertEqual(code, 1, out)
        self.assertIn('was put back', out)
        self.assertEqual((self.answer(), self.files()), ('1.0.0', before))

    def test_update_stops_with_the_kit_controller(self):
        self.installed()
        kit = self.kit('2.0.0')
        code, out = self.install(kit)
        self.assertEqual(code, 0, out)
        self.assertEqual(Path(f'{self.log}.stopctl').read_text(), str(kit / 'scripts/install/switchboard.ps1'))

    def test_undo_leaves_other_tasks_and_announcers_alone(self):
        ctl = (INSTALL / 'switchboard.ps1').read_text()
        verb = ctl[ctl.index("    'stop-setup' {"):ctl.index("    'stop' { Stop-Parts")]
        ours = 'wscript.exe"/work/SwitchboardServer.vbs"'
        def stamp(xml):
            return hashlib.sha256(xml.encode()).digest().hex('-').upper()
        for action, expected, code in (('other.exe', '', 1), (ours, 'none', 1), (ours, stamp('old trigger'), 1),
                                       (ours, stamp('current trigger'), 0), ('', '', 0)):
            script = r"""
$ErrorActionPreference = 'Stop'
$IsRealBase = $true
$Tasks = @('SwitchboardServer')
$Base = '/work'
$App = '/work/app'
$HubExe = '/work/hub.exe'
$Dl = '/work/downloads'
function Test-Path { return $true }
function Task-Here { return $true }
function Task-Runs { return $env:ACTION }
function New-Object {
    $task = [pscustomobject]@{ Xml='current trigger' }
    $task | Add-Member ScriptMethod Connect { }
    $task | Add-Member ScriptMethod GetFolder { return $this }
    $task | Add-Member ScriptMethod GetTask { return $this }
    return $task
}
function Run-Out { Write-Output 'removed' | Out-Host }
function Task-Left { return '' }
function Announcer { [pscustomobject]@{ ProcessId=2; ParentProcessId=3; CreationDate=4 } }
function Get-CimInstance { }
function Procs { }
function Stop-Process { throw 'Stopped another service' }
switch ('stop-setup') {
""" + verb + "}\nexit 0"
            r = subprocess.run([PWSH, '-NoProfile', '-Command', script], env=dict(self.env, ACTION=action, SB_SETUP_SwitchboardServer=expected),
                               capture_output=True, text=True)
            self.assertEqual(r.returncode, code, r.stderr)
            self.assertEqual('removed' in r.stdout, action == ours and code == 0, r.stdout)
            self.assertEqual(r.stderr, '')

    def test_legacy_downloads_must_serve_our_directory(self):
        ctl = (INSTALL / 'switchboard.ps1').read_text()
        match = ctl[ctl.index('function Old-Downloads'):ctl.index('function Procs')]
        script = match + r"""
$IsRealBase = $true
$Dl = 'C:\Example Folder\downloads'
Old-Downloads 'python.exe -m http.server 8131 --directory "C:\Example Folder\downloads"'
Old-Downloads 'python.exe -m http.server 8131 --directory "C:\Example Folder\downloads-other"'
Old-Downloads 'python.exe -m http.server 8131'
Old-Downloads 'python.exe -m http.server 81310 --directory "C:\Example Folder\downloads"'
"""
        r = subprocess.run([PWSH, '-NoProfile', '-Command', script], env=self.env, capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(r.stdout.splitlines(), ['True', 'False', 'False', 'False'])

    def test_each_step_that_fails_puts_everything_back(self):
        self.installed()
        before = self.files()
        steps = {
            'the server': dict(FAKE_AT_STOP='rm -r new/app'),
            'the hub': dict(FAKE_AT_STOP='rm new/switchboard-hub.exe'),
            'the downloads': dict(FAKE_AT_STOP='rm -r new/downloads'),
            'Python': dict(FAKE_AT_STOP='rm -r python.new'),
            'the command': dict(FAKE_AT_STOP=f'rm "{self.tmp}/kit-2.0.0/scripts/install/switchboard.ps1"'),
            'the server task': dict(FAKE_NO_TASK='SwitchboardServer'),
            'the downloads task': dict(FAKE_NO_TASK='SwitchboardDownloads'),
        }
        for step, env in steps.items():
            with self.subTest(step=step):
                code, out = self.install(self.kit('2.0.0'), **env)
                self.assertEqual(code, 1, out)
                self.assertIn('The server that was here before was put back. Switchboard 1.0.0 is running now.', out)
                self.assertEqual(self.answer(), '1.0.0')
                self.assertEqual(self.files(), before)
        with self.subTest(step='the new server does not start'):
            code, out = self.install(self.kit('2.0.0', server=BAD), SWITCHBOARD_INSTALL_WAIT='4')
            self.assertEqual(code, 1, out)
            self.assertIn('install-server: the new server did not start. The server that was here before was put back. '
                          'Switchboard 1.0.0 is running now.', out)
            self.assertEqual((self.answer(), self.files()), ('1.0.0', before))
        self.installed('2.0.0')

    def test_direct_address_recovery_uses_current_ports(self):
        self.installed()
        new = []
        while len(new) < 3:
            port = str(free_port(lease=self.addCleanup))
            if port not in new and port not in self.env.values():
                new.append(port)
        code, out = self.install(self.kit('2.0.0'), '-Ports', ','.join(new), '-NoStart')
        self.assertEqual(code, 0, out)
        self.assertIn(f'change the port to {new[0]}', out)
        self.assertIn(f'new code and command for hub port {new[2]}', out)
        new = new[1:] + new[:1]  # three other ports than now, and the hub goes
        code, out = self.install(self.kit('3.0.0'), '-Ports', ','.join(new), '-NoStart', '-NoHub')
        self.assertEqual(code, 0, out)
        self.assertIn(f'change the port to {new[0]}', out)
        self.assertNotIn('for hub port', out)

    def test_unconfirmed_ports_are_not_reported_restored(self):
        self.installed()
        path = self.home / '.config' / 'switchboard' / 'ports.json'
        data = json.loads(path.read_text())
        data['moving_from'] = [1]
        path.write_text(json.dumps(data))
        code, out = self.install(self.kit('2.0.0'), '-NoStart')
        self.assertEqual(code, 1, out)
        self.assertIn('Check ports.json', out)
        self.assertNotIn('was put back', out)
        self.assertEqual(json.loads(path.read_text()), data)

    def test_the_ports_go_back_too(self):
        self.installed()
        cfg = self.home / '.config' / 'switchboard'
        before, kept = self.files(), (cfg / 'ports.json').read_bytes()
        new = []
        while len(new) < 3:
            p = str(free_port(lease=self.addCleanup))
            if p not in new and p not in self.env.values():
                new.append(p)
        for what, args, kw, env in (('the new server does not start', (), dict(server=BAD), dict(SWITCHBOARD_INSTALL_WAIT='4')),
                                    ('nothing new was to start', ('-NoStart',), {}, dict(FAKE_NO_TASK='SwitchboardDownloads'))):
            with self.subTest(what):
                code, out = self.install(self.kit('2.0.0', **kw), '-Ports', ','.join(new), *args, **env)
                self.assertEqual(code, 1, out)
                self.assertIn('Switchboard 1.0.0 is running now.', out)
                self.assertEqual((self.answer(), self.files(), (cfg / 'ports.json').read_bytes()), ('1.0.0', before, kept))

    def test_a_copy_that_fails_never_stops_the_server(self):
        self.installed()
        before = self.files()
        for f in ('native/dist/switchboard-hub.exe', 'native/dist/switchboard-node.exe', 'server/server.py'):
            with self.subTest(file=f):
                kit = self.kit('2.0.0')
                (kit / f).chmod(0)
                code, out = self.install(kit)
                self.assertEqual(code, 1, out)
                self.assertIn('Nothing was changed.', out)
                self.assertNotIn('ctl stop', self.calls())
                self.assertEqual((self.answer(), self.files()), ('1.0.0', before))

    def test_a_file_that_cannot_be_deleted_does_not_put_one_server_in_the_other(self):
        self.installed()
        kit = self.kit('2.0.0', server=BAD)
        held = kit / 'server' / 'held'
        held.mkdir()
        (held / 'x').write_text('')
        code, out = self.install(kit, SWITCHBOARD_INSTALL_WAIT='4', FAKE_AT_STOP='chmod 555 new/app/server/held')
        self.assertEqual(code, 1, out)
        self.assertEqual(self.answer(), '1.0.0')
        self.assertEqual(sorted(p.name for p in (self.base / 'app').iterdir()), ['VERSION', 'agent', 'install', 'server'])

    def test_nothing_is_moved_into_a_folder_that_is_there(self):
        text = (INSTALL / 'install-server.ps1').read_text()
        move = text[text.index('function MoveTo('):text.index('function SetAside(')]
        for d in ('a', 'b'):
            (self.tmp / d).mkdir()
        r = subprocess.run([PWSH, '-NoProfile', '-c', f"$ErrorActionPreference='Stop'; $Tries=1; {move}\nMoveTo '{self.tmp}/a' '{self.tmp}/b'"],
                           env=self.env, capture_output=True, text=True)
        self.assertNotEqual(r.returncode, 0)
        self.assertEqual(list((self.tmp / 'b').iterdir()), [])

    def test_a_folder_moves_whole_or_not_at_all(self):
        """Move-Item copies and deletes when a file in the folder is open, and leaves half of it in each place."""
        text = (INSTALL / 'install-server.ps1').read_text()
        move = text[text.index('function MoveTo('):text.index('function SetAside(')]
        half = "function Move-Item { Rename-Item (Join-Path $args[1] 'x') 'half'; throw 'in use' }"
        (self.tmp / 'a').mkdir()
        (self.tmp / 'a' / 'x').write_text('')
        (self.tmp / 'f').write_text('one file')
        r = subprocess.run([PWSH, '-NoProfile', '-c', f"$ErrorActionPreference='Stop'; $Tries=1; {half}; {move}\nMoveTo '{self.tmp}/a' '{self.tmp}/b'; "
                            f"MoveTo '{self.tmp}/f' '{self.tmp}/g'"], env=self.env, capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(([p.name for p in (self.tmp / 'b').iterdir()], (self.tmp / 'g').read_text()), (['x'], 'one file'))
        self.assertFalse((self.tmp / 'a').exists() or (self.tmp / 'f').exists())

    def test_killed_port_move_restores_saved_addresses_before_next_install(self):
        self.installed()
        cfg = self.home / '.config' / 'switchboard'
        kept = (cfg / 'ports.json').read_bytes()
        origins = {'origins': [f'http://127.0.0.1:{self.port}']}
        (cfg / 'server.json').write_text(json.dumps(origins))
        kit = self.kit('2.0.0')
        script = kit / 'scripts/install/install-server.ps1'
        # Stop just after saving the move, leaving the recovery files as a killed installer would.
        cut = "    SetAside 'app'"
        source = script.read_text()
        self.assertIn(cut, source)
        script.write_text(source.replace(cut, "    throw 'interrupted after ports'", 1).replace(
            "    if (-not $Done) {", "    if ($false) {", 1))
        ports = ','.join(str(free_port(lease=self.addCleanup)) for _ in range(3))
        code, out = self.install(kit, '-Ports', ports)
        self.assertEqual(code, 1, out)
        self.assertIn('interrupted after ports', out)
        self.assertNotEqual(json.loads((cfg / 'server.json').read_text()), origins)
        # Fail before the next install can write its own ports.
        code, out = self.install(self.kit('3.0.0'), '-HubBinary', str(self.tmp / 'missing'))
        self.assertEqual(code, 1, out)
        self.assertIn('there is no hub', out)
        self.assertEqual((cfg / 'ports.json').read_bytes(), kept)
        self.assertEqual(json.loads((cfg / 'server.json').read_text()), origins)
        self.assertEqual(self.answer(), '1.0.0')

    def test_a_run_that_was_killed_is_undone_by_the_next_one(self):
        self.installed()
        before = self.files()
        old = self.base / 'old'
        old.mkdir()
        (old / 'had.txt').write_text('\n'.join(p.name for p in self.base.iterdir() if p != old) + '\n*running', encoding='utf-16')
        for n in ('app', 'python', 'switchboard-hub.exe'):
            (self.base / n).rename(old / n)
        (self.base / 'app').mkdir()  # half of a new server
        (self.base / 'by-hand.txt').write_text('new')
        code, out = self.install(self.kit('2.0.0', server=BAD), SWITCHBOARD_INSTALL_WAIT='4')
        self.assertEqual(code, 1, out)
        self.assertIn('The last update stopped before it finished.', out)
        self.assertEqual((self.answer(), self.files()), ('1.0.0', before))

    def test_a_first_install_that_does_not_start_says_so(self):
        code, out = self.install(self.kit('1.0.0', server=BAD), SWITCHBOARD_INSTALL_WAIT='4')
        self.assertEqual(code, 1, out)
        self.assertIn('install-server: the server did not start. See: powershell -File', out)
        self.assertNotIn('put back', out)
        self.assertTrue((self.base / 'switchboard.ps1').exists(), 'for its logs')


class Announcer(Windows):
    """dns-sd outlives a server that is ended, and runs in its app folder, so that folder could not be replaced."""

    def test_an_update_ends_the_one_the_old_server_left(self):
        self.installed()
        ps = self.announcers()
        self.installed('2.0.0')  # (switchboard.ps1 is a stand-in here, as the one on the PC may be an old one)
        self.only_ours_ended(ps)

    def test_stopping_the_server_ends_it(self):
        self.base.mkdir()
        shutil.copy(INSTALL / 'switchboard.ps1', self.base)
        ps = self.announcers()
        r = subprocess.run([PWSH, '-NoProfile', '-File', str(self.base / 'switchboard.ps1'), 'stop'], env=self.env, capture_output=True, text=True)
        self.assertEqual((r.returncode, r.stdout.strip()), (0, 'Stopped.'), r.stderr)
        self.only_ours_ended(ps)

    def test_a_second_server_never_ends_the_first_ones(self):
        """With only SWITCHBOARD_BASE set, the port is in that server's env.txt. Without one nobody knows it."""
        kit, second = self.kit('1.0.0'), self.home / 'second'
        env = dict(SWITCHBOARD_BASE=str(second), SWITCHBOARD_PORT=None, FAKE_LOG=str(self.log))
        for what, files, ended in (('noted', {'by-hand.txt': '', 'env.txt': 'SWITCHBOARD_PORT=9130'}, True),
                                   ('no env.txt', {'by-hand.txt': ''}, False), ('no port in it', {'by-hand.txt': '', 'env.txt': 'SWITCHBOARD_TZ=UTC'}, False),
                                   ('no notes at all', {}, False)):
            for how in ('uninstall', 'stop', 'stop, run from its folder with nothing set'):
                if 'nothing set' in how and not files:
                    continue  # (only its by-hand.txt says that it's a server of its own)
                with self.subTest(what, how=how):
                    shutil.rmtree(second, ignore_errors=True)
                    second.mkdir()
                    for name, text in files.items():
                        (second / name).write_text(text, encoding='utf-16')
                    self.announcers()
                    rows = json.loads(Path(f'{self.log}.procs').read_text())[:2]
                    ps = []
                    for row, port in zip(rows, (8130, 9130)):
                        ps.append(subprocess.Popen(['sleep', '600']))
                        self.addCleanup(lambda p=ps[-1]: (p.kill(), p.wait()))
                        row.update(ProcessId=ps[-1].pid, CommandLine=f'dns-sd.exe -R x _switchboard._tcp local {port} url=http://192.0.2.5')
                    Path(f'{self.log}.procs').write_text(json.dumps(rows))
                    if how == 'uninstall':
                        code, out = self.install(kit, '-Uninstall', **env)
                    else:
                        shutil.copy(INSTALL / 'switchboard.ps1', second)
                        r = subprocess.run([PWSH, '-NoProfile', '-File', str(second / 'switchboard.ps1'), 'stop'], capture_output=True, text=True,
                                           env={k: v for k, v in dict(self.env, **env).items() if v is not None and (how == 'stop' or k != 'SWITCHBOARD_BASE')})
                        code, out = r.returncode, r.stdout + r.stderr
                    self.assertEqual(code, 0, out)
                    if ended:
                        ps[1].wait(5)
                    self.assertEqual([p.poll() is None for p in ps], [True, not ended])

    def test_noted_port_overrides_env_port_on_uninstall(self):
        """With 9130 noted in env.txt and 8140 in the shell, only 9130's dns-sd is stopped."""
        kit, second = self.kit('1.0.0'), self.home / 'second-noted'
        second.mkdir()
        shutil.copy(INSTALL / 'switchboard.ps1', second)
        (second / 'by-hand.txt').write_text('', encoding='utf-16')
        (second / 'env.txt').write_text('SWITCHBOARD_PORT=9130\n', encoding='utf-16')
        ps = [subprocess.Popen(['sleep', '600']) for _ in range(2)]
        for p in ps:
            self.addCleanup(lambda p=p: (p.kill(), p.wait()))
        rows = [
            {'Name': 'dns-sd.exe', 'ProcessId': ps[0].pid, 'CommandLine': 'dns-sd.exe -R x _switchboard._tcp local 9130 url=http://192.0.2.5'},
            {'Name': 'dns-sd.exe', 'ProcessId': ps[1].pid, 'CommandLine': 'dns-sd.exe -R x _switchboard._tcp local 8140 url=http://192.0.2.5'},
        ]
        Path(f'{self.log}.procs').write_text(json.dumps(rows))
        check = 'printf %s "$SWITCHBOARD_PORT" > "$FAKE_LOG.port"'
        code, out = self.install(kit, '-Uninstall', SWITCHBOARD_BASE=str(second), SWITCHBOARD_PORT='8140',
                                 FAKE_LOG=str(self.log), FAKE_AT_STOP=check)
        self.assertEqual(Path(f'{self.log}.port').read_text(), '9130')
        self.assertEqual(code, 0, out)
        ps[0].wait(5)
        self.assertEqual([p.poll() is None for p in ps], [False, True])

    def test_base_only_server_ends_only_its_own_child_dns_sd(self):
        """With only SWITCHBOARD_BASE set (no port noted), dns-sd is matched by its server parent PID and start time."""
        kit, second = self.kit('1.0.0'), self.home / 'second-base-only'
        second.mkdir()
        ps = [subprocess.Popen(['sleep', '600']) for _ in range(7)]
        for p in ps:
            self.addCleanup(lambda p=p: (p.kill(), p.wait()))
        # Match Join-Path in StopServer. On the Linux PowerShell runner a literal
        # backslash in the fake command line would never match the resolved script.
        script = second / 'app' / 'server' / 'server.py'
        srv_cmd = f'python.exe "{script}"'
        rows = [
            {'Name': 'python.exe', 'ProcessId': 4242, 'CreationDate': '2026-12-27T10:00:00', 'CommandLine': srv_cmd},
            {'Name': 'dns-sd.exe', 'ProcessId': ps[0].pid, 'ParentProcessId': 4242, 'CreationDate': '2026-12-27T10:00:05',
             'CommandLine': 'dns-sd.exe -R x _switchboard._tcp local 9130 url=http://192.0.2.5'},
            {'Name': 'dns-sd.exe', 'ProcessId': ps[1].pid, 'ParentProcessId': 4242, 'CreationDate': '2026-12-27T09:59:00',
             'CommandLine': 'dns-sd.exe -R x _switchboard._tcp local 9130 url=http://192.0.2.5'},  # older than parent
            {'Name': 'dns-sd.exe', 'ProcessId': ps[2].pid, 'ParentProcessId': 9999, 'CreationDate': '2026-12-27T10:00:05',
             'CommandLine': 'dns-sd.exe -R x _switchboard._tcp local 8130 url=http://192.0.2.5'},  # other server
        ]
        for i, command in enumerate((srv_cmd.replace('server.py', 'server.py.old'), srv_cmd, srv_cmd,
                                     srv_cmd.replace('second-base-only', 'second-base-only-copy'))):
            rows.extend([dict(rows[0], ProcessId=800+i, CommandLine=command,
                              CreationDate=None if i == 1 else rows[0]['CreationDate']),
                         dict(rows[1], ProcessId=ps[3+i].pid, ParentProcessId=800+i,
                              CreationDate=None if i == 2 else rows[1]['CreationDate'])])
        Path(f'{self.log}.procs').write_text(json.dumps(rows))
        code, out = self.install(kit, '-Uninstall', SWITCHBOARD_BASE=str(second), SWITCHBOARD_PORT=None, FAKE_LOG=str(self.log))
        self.assertEqual(code, 0, out)
        ps[0].wait(5)
        self.assertEqual([p.poll() is None for p in ps], [False] + [True] * 6)


class Again(Windows):
    """What an earlier run was told is kept by the next one (#321)."""

    def test_the_hub_stays_on_the_address_it_was_given(self):
        code, out = self.install(self.kit('1.0.0'), SWITCHBOARD_HUB_LISTEN='127.0.0.1:8132')
        self.assertEqual(code, 0, out)
        self.installed('2.0.0')
        self.assertIn('SWITCHBOARD_HUB_LISTEN=127.0.0.1:8132', (self.base / 'SwitchboardHub.vbs').read_text('utf-16'))

    def test_a_server_run_by_hand_keeps_its_ports(self):
        code, out = self.install(self.kit('1.0.0'), '-NoTasks', SWITCHBOARD_HUB_PORT='9132')
        self.assertEqual(code, 0, out)
        code, out = self.install(self.kit('2.0.0'), '-NoTasks', SWITCHBOARD_PORT=None, SWITCHBOARD_DOWNLOADS_PORT=None, SWITCHBOARD_HUB_PORT=None)
        self.assertEqual(code, 0, out)
        self.assertEqual(self.calls().count('ctl restart'), 1)
        kept = (self.base / 'env.txt').read_text('utf-16')
        self.assertIn(f'SWITCHBOARD_PORT={self.port}', kept)
        self.assertIn('SWITCHBOARD_HUB_PORT=9132', kept)

    def other_program(self):
        """Another program that listens on the server's port."""
        s = socket.create_server(('127.0.0.1', self.port))
        self.addCleanup(s.close)
        return s

    def test_a_port_another_program_has(self):
        self.other_program()
        code, out = self.install(self.kit('1.0.0'))
        self.assertEqual(code, 1, out)
        self.assertRegex(out, rf'already uses port {self.port}\.')
        self.assertIn('-OtherPorts', out)
        self.assertFalse((self.base / 'app').exists())

    def test_other_ports_and_an_update_that_keeps_them(self):
        self.other_program()
        was = [int(self.env[k]) for k in ('SWITCHBOARD_PORT', 'SWITCHBOARD_DOWNLOADS_PORT', 'SWITCHBOARD_HUB_PORT')]
        kit = self.kit('1.0.0')
        code, out = self.install(kit, '-OtherPorts')
        self.assertEqual(code, 0, out)
        kept = json.loads((self.home / '.config' / 'switchboard' / 'ports.json').read_text())
        self.assertNotEqual(kept['server'], was[0])
        self.assertEqual([kept['downloads'], kept['hub']], was[1:])
        self.port = kept['server']
        self.assertEqual(self.answer(), '1.0.0')
        # an update says nothing about ports; the stand-in server reads its port from the environment
        code, out = self.install(self.kit('2.0.0'), SWITCHBOARD_PORT=str(self.port), SWITCHBOARD_DOWNLOADS_PORT=None, SWITCHBOARD_HUB_PORT=None)
        self.assertEqual(code, 0, out)
        self.assertEqual(self.answer(), '2.0.0')
        self.assertIn(f'SWITCHBOARD_HUB_LISTEN=0.0.0.0:{was[2]}', (self.base / 'SwitchboardHub.vbs').read_text('utf-16'))

    def test_custom_server_folder_and_restart_command(self):
        folder = self.tmp / 'Other home'
        code, out = self.install(self.kit('1.0.0'), '-NoTasks', '-NoStart', SWITCHBOARD_BASE=str(folder))
        self.assertEqual(code, 0, out)
        self.assertIn(f'Server folder: {folder}', out)
        command = folder / 'switchboard.ps1'
        self.assertTrue(command.is_file())
        self.assertIn(f'powershell -NoProfile -ExecutionPolicy Bypass -File "{command}" start', out)

    def test_new_home_enables_keys_once_without_an_offer(self):
        for version in ('1.0.0', '2.0.0'):
            kit = self.kit(version)
            (kit / 'server' / 'keys.py').write_text("print('off')\n")
            code, out = self.install(kit, link=True)
            self.assertEqual(code, 0, out)
            self.assertEqual('ctl keys' in self.calls(), version == '1.0.0')
            self.assertNotIn('ctl code', self.calls())

    def test_keys_only_is_not_opened(self):
        kit = self.kit('1.0.0')
        (kit / 'server' / 'keys.py').write_text("print('only')\n")
        code, out = self.install(kit, '-Keys')
        self.assertEqual(code, 0, out)
        self.assertIn('Keys only is on here and stays on.', out)
        self.assertNotIn('ctl keys', self.calls())

    def test_optional_settings_and_what_starts_at_sign_in(self):
        kit = self.kit('1.0.0')
        (kit / 'scripts' / 'install' / 'setup.py').write_text('import sys\nprint(sys.argv[1:])\n')
        code, out = self.install(kit, '-Logon', '-Set', 'ai_chat_names=on,ai_ask_cards=off')
        self.assertEqual(code, 0, out)
        self.assertIn(f"['--server', 'http://127.0.0.1:{self.port}', '--set', 'ai_chat_names=on,ai_ask_cards=off']", out)
        self.assertEqual(out.count('The server starts when you sign in'), 2, 'before it and in the last lines')
        # An update without flags preserves sign-in startup, including when <Enabled> is omitted from XML.
        task = self.tmp / 'tasks' / 'SwitchboardServer'
        task.write_text(task.read_text('utf-16').replace('<Enabled>true</Enabled>', ''), encoding='utf-16')
        code, out = self.install(self.kit('1.0.1'))
        self.assertEqual(code, 0, out)
        self.assertIn('<Enabled>true</Enabled>', task.read_text('utf-16'))
        code, out = self.install(kit, '-NoTasks')
        self.assertEqual(code, 0, out)
        self.assertNotIn('--set', out)
        self.assertEqual(out.count("The server doesn't start by itself."), 2)
        code, out = self.install(kit, '-NoStart', '-Set', 'ai_chat_names=on')
        self.assertEqual(code, 1, out)
        self.assertEqual(self.calls(), [], 'said before anything is touched')


class NoHub(Windows):
    def hub(self):
        return ((self.base / 'switchboard-hub.exe').exists(), (self.base / 'SwitchboardHub.vbs').exists(), (self.tmp / 'tasks' / 'SwitchboardHub').exists())

    def test_the_hub_that_was_here_goes_once_the_new_server_runs(self):
        self.installed()
        before = self.files()
        code, out = self.install(self.kit('2.0.0', server=BAD), '-NoHub', SWITCHBOARD_INSTALL_WAIT='4')
        self.assertEqual(code, 1, out)
        self.assertNotIn('is stopped and removed', out)
        self.assertEqual((self.answer(), self.files(), self.hub()), ('1.0.0', before, (True, True, True)))
        for version, said in (('3.0.0', 1), ('4.0.0', 0)):
            code, out = self.install(self.kit(version), '-NoHub')
            self.assertEqual(code, 0, out)
            self.assertEqual(out.count('The hub that was here is stopped and removed (-NoHub).'), said, out)
            self.assertNotIn('could not be removed', out)
            self.assertEqual((self.answer(), self.hub()), (version, (False, False, False)))
        self.installed('5.0.0')
        self.assertEqual(self.hub(), (True, True, True))

    def test_a_logon_task_that_stays_is_named(self):
        self.installed()
        code, out = self.install(self.kit('2.0.0'), '-NoHub', FAKE_KEEP_TASK='SwitchboardHub')
        self.assertEqual(code, 0, out)
        self.assertIn('The logon task SwitchboardHub could not be removed', out)
        self.assertEqual(self.answer(), '2.0.0')


class Standby(Windows):
    ALL = ['SwitchboardDownloads', 'SwitchboardHub', 'SwitchboardServer']

    def tasks(self):
        return sorted(p.name for p in (self.tmp / 'tasks').iterdir())

    def test_a_standby_starts_nothing_at_sign_in_until_it_is_installed_again(self):
        for flag in ('-Standby', '-NoTasks'):
            with self.subTest(flag=flag):
                self.installed()
                self.assertEqual(self.tasks(), self.ALL)
                code, out = self.install(self.kit('1.0.0'), flag)
                self.assertEqual(code, 0, out)
                self.assertIn('Switchboard no longer starts when you sign in.', out)
                self.assertEqual(self.tasks(), [])
                if flag == '-Standby':
                    self.assertIsNone(self.answer(0.5))
                else:
                    self.assertEqual(self.answer(), '1.0.0')
                # a plain install keeps that choice; -Logon takes it back
                self.assertEqual(self.install(self.kit('1.0.0'))[0], 0)
                self.assertEqual(self.tasks(), [])
                code, out = self.install(self.kit('1.0.0'), '-Logon')
                self.assertEqual(code, 0, out)
                self.assertEqual(self.tasks(), self.ALL)
        self.assertFalse((self.base / 'by-hand.txt').exists())

    def test_failed_move_from_manual_start_leaves_no_new_logon_tasks(self):
        code, out = self.install(self.kit('1.0.0'), '-NoTasks')
        self.assertEqual(code, 0, out)
        code, out = self.install(self.kit('2.0.0'), '-Logon', FAKE_NO_TASK='SwitchboardDownloads')
        self.assertEqual(code, 1, out)
        self.assertEqual(self.answer(), '1.0.0')
        self.assertTrue((self.base / 'by-hand.txt').exists())
        self.assertEqual(self.tasks(), [])

    def test_failed_login_change_restores_the_trigger_on_each_replaced_task(self):
        self.installed()
        tasks = self.tmp / 'tasks'
        before = {name: (tasks / name).read_text('utf-16') for name in self.ALL}
        code, out = self.install(self.kit('2.0.0'), '-Logon', FAKE_NO_TASK='SwitchboardDownloads')
        self.assertEqual(code, 1, out)
        self.assertEqual(self.answer(), '1.0.0')
        self.assertEqual({name: (tasks / name).read_text('utf-16') for name in self.ALL}, before)

    def test_a_task_that_cannot_be_removed_puts_the_server_back(self):
        self.installed()
        before = self.files()
        code, out = self.install(self.kit('2.0.0'), '-Standby', FAKE_KEEP_TASK='SwitchboardDownloads')
        self.assertEqual(code, 1, out)
        self.assertIn('could not remove the logon task SwitchboardDownloads', out)
        self.assertEqual((self.tasks(), self.answer(), self.files()), (self.ALL, '1.0.0', before))

    def test_an_update_of_a_standby_that_was_killed_starts_nothing(self):
        self.installed()
        code, out = self.install(self.kit('1.0.0'), '-Standby')
        self.assertEqual(code, 0, out)
        # killed right after the list was written; the next run ends before it gets to stop anything
        kit = self.kit('2.0.0')
        self.install(kit, '-Standby', FAKE_AT_STOP='cp old/had.txt "$FAKE_LOG.had"')
        had = Path(f'{self.log}.had').read_text('utf-16')
        self.assertIn('app', had.split())
        self.assertNotIn('*running', had)
        old = self.base / 'old'
        old.mkdir()
        shutil.copy(f'{self.log}.had', old / 'had.txt')
        self.log.write_text('')
        code, out = self.install(self.kit('3.0.0'), '-Standby')
        self.assertEqual(code, 0, out)
        self.assertIn('The last update stopped before it finished.', out)
        self.assertNotIn('ctl start', self.calls())
        self.assertIsNone(self.answer(0.5))

    def test_a_killed_update_of_a_running_server_is_written_down_as_one(self):
        self.installed()
        self.install(self.kit('2.0.0'), FAKE_AT_STOP='cp old/had.txt "$FAKE_LOG.had"')
        self.assertIn('*running', Path(f'{self.log}.had').read_text('utf-16').split())

    def test_logon_tasks_that_could_not_be_looked_for_are_named(self):
        code, out = self.install(self.kit('1.0.0'), '-Standby', FAKE_NO_QUERY='1')
        self.assertEqual(code, 0, out)
        self.assertIn('Windows did not say whether the logon task SwitchboardServer is still there', out)

    def test_a_second_server_leaves_the_real_ones_tasks(self):
        self.installed()
        code, out = self.install(self.kit('2.0.0'), '-NoTasks', '-NoStart', SWITCHBOARD_BASE=str(self.tmp / 'second'), SWITCHBOARD_PORT=str(free_port(lease=self.addCleanup)))
        self.assertEqual(code, 0, out)
        self.assertEqual((self.tasks(), self.answer()), (self.ALL, '1.0.0'))


if __name__ == '__main__':
    unittest.main()
