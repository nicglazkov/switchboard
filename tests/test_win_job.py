"""Run on Windows in a scratch checkout. No task registration or listeners."""
import ctypes
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time
import unittest

from tests import no_tasks

ROOT = Path(__file__).resolve().parents[1]


@unittest.skipUnless(sys.platform == 'win32', 'Windows jobs')
class JobTest(unittest.TestCase):
    def test_maintenance(self):
        self.exercise(('restart', 'stop'))

    def test_kit_update_keeps_terminal_schemes(self):
        no_tasks.expect('schtasks')  # the installer asks whether the task is there, and gets no from the stand-in
        self.exercise(('install',))

    def exercise(self, verbs):
        k = ctypes.WinDLL('kernel32', use_last_error=True)
        k.CreateJobObjectW.restype = ctypes.c_void_p
        for verb in verbs:
            with tempfile.TemporaryDirectory(dir=ROOT) as folder:
                base = Path(folder)
                server = base / 'app/server/server.py'
                server.parent.mkdir(parents=True)
                shutil.copy(ROOT / 'scripts/install/switchboard.ps1', base)
                (base / 'by-hand.txt').touch()
                if verb == 'install':
                    kit = base / 'kit'
                    for sub in ('server', 'scripts/install', 'agent', 'native/crates/sb-core/src/term'):
                        dest = kit / sub
                        dest.mkdir(parents=True)
                        for f in (ROOT / sub).glob('*'):
                            if f.is_file() and f.suffix in ('.py', '.ps1', '.sh', '.json', '.pem'):
                                shutil.copy(f, dest)
                    (kit / 'VERSION').write_text('0.9.58')
                    (base / 'app/VERSION').write_text('0.9.57')
                    (base / 'schtasks.cmd').write_text('@exit /b 1')
                server.write_text(f"""
import sys, time
from pathlib import Path
sys.path.insert(0, {str(ROOT / 'server')!r})
import serverctl, json
def schedule(command, *, env, **kwargs):
    assert command[-1] == serverctl.winhome.MAINTENANCE
    Path('request').write_text(json.dumps([env['SB_PROGRAM'], env['SB_ARGUMENTS']]))
serverctl.winhome.subprocess.run = schedule
while not Path('go').exists(): time.sleep(.05)
args = serverctl.winhome.shell() + ['-Command',
    "& ./switchboard.ps1 {verb}; Start-Sleep 2; Set-Content done completed"]
if {verb == 'install'}:
    args = serverctl.winhome.shell() + ['-File', 'kit/scripts/install/install-server.ps1',
        '-NoTasks', '-NoSetup', '-NoStart', '-NoLink', '-NoHub', '-NoKeys', '-KeepPython']
if {verb != 'restart'}:
    args = [sys.executable, '-I', '-c', 'import subprocess,sys;subprocess.check_call(sys.argv[1:])', *args]
serverctl.detach(args, 'test', Path.cwd() / 'log')
time.sleep(35)
""")
                env = dict(os.environ, HOME=folder, USERPROFILE=folder, LOCALAPPDATA=folder,
                           SWITCHBOARD_BASE=folder, SWITCHBOARD_HUB_URL='http://127.0.0.1:1',
                           SWITCHBOARD_PORT='21771', SWITCHBOARD_DOWNLOADS_PORT='21772')
                if verb == 'install':
                    env['PSModulePath'] = str(Path(env['SYSTEMROOT']) / 'System32/WindowsPowerShell/v1.0/Modules')
                    env['PATH'] = folder + os.pathsep + env['PATH']
                    env.pop('SWITCHBOARD_PORT')
                    env['SWITCHBOARD_CONFIG_DIR'] = str(base / 'config')
                    env['SWITCHBOARD_STATE_DIR'] = str(base / 'state')
                job = ctypes.c_void_p(k.CreateJobObjectW(None, None))  # no BREAKAWAY_OK
                with subprocess.Popen([sys.executable, str(server)], cwd=base, env=env) as p:
                    try:
                        self.assertTrue(k.AssignProcessToJobObject(job, ctypes.c_void_p(p._handle)))
                        (base / 'go').touch()
                        # Stand in for the scheduler outside the restricted job.
                        for _ in range(100):
                            if (base / 'request').exists():
                                break
                            time.sleep(.1)
                        exe, args = json.loads((base / 'request').read_text())
                        worker = subprocess.Popen(f'"{exe}" {args}', cwd=base, env=env)
                        self.assertNotEqual(p.wait(30), 0)
                    finally:
                        k.TerminateJobObject(job, 9)
                        k.CloseHandle(job)
                    self.assertEqual(worker.wait(30), 0)
                    if verb == 'install':
                        self.assertEqual((base / 'app/VERSION').read_text().strip(), '0.9.58', (base / 'log').read_bytes())
                        check = ("import server; "
                                 "assert server.appearance(dict(term=dict(scheme='dracula')))['term']['scheme']=='dracula'")
                        subprocess.run([sys.executable, '-c', check], cwd=server.parent, env=env, check=True)
                        continue
                    self.assertTrue((base / 'done').exists(), (base / 'log').read_bytes())


if __name__ == '__main__':
    unittest.main()
