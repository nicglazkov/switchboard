"""A Codex chat on an API key on Linux (#300), run for real: Switchboard's own tmux on a socket in a temp folder, a
stand-in codex and a stand-in secret-tool. The computer's own keyring and tmux are never asked."""
import json, os, shutil, subprocess, sys, time, unittest
from pathlib import Path
from tests.test_codex import NOW, SECRET, CodexBase

BUS = 'unix:path=/nowhere/stand-in-bus'
# Answers only on the bus it was given, as the real one does. The key comes from a file the test keeps outside sbhome.
SECRET_TOOL = r'''#!%s
import os, sys
if os.environ.get('DBUS_SESSION_BUS_ADDRESS') != %r:
    sys.exit(1)
if sys.argv[1:2] == ['lookup'] and sys.argv[-1] == 'account-personal/OPENAI_API_KEY':
    sys.stdout.write(open(%r).read())
    sys.exit(0)
sys.exit(1)
'''
CODEX = r'''#!%s
import json, os, sys
if sys.argv[1:] == ['--version']:
    print('codex-cli 0.178.0')
    sys.exit(0)
with open(%r + '.tmp', 'w') as f:
    json.dump({'argv': sys.argv, 'key_ok': os.environ.get('OPENAI_API_KEY') == open(%r).read()}, f)
os.replace(%r + '.tmp', %r)
'''
# Ends what a test left, also when the test failed or its run was killed: it waits until its input closes, which happens
# when the test's own process goes, then ends every program with the test's temp folder in its command or as its folder.
SWEEP = r'''
import os, sys, time
sys.stdin.read()
tmp, quiet, end = sys.argv[1], 0, time.monotonic() + 15
while quiet < 3 and time.monotonic() < end:
    found = False
    for p in filter(str.isdigit, os.listdir('/proc')):
        try:
            if int(p) != os.getpid() and (tmp.encode() in open(f'/proc/{p}/cmdline', 'rb').read()
                                          or os.readlink(f'/proc/{p}/cwd').startswith(tmp + '/')):
                os.kill(int(p), 9)
                found = True
        except OSError:
            pass
    quiet = 0 if found else quiet + 1
    time.sleep(0.1)
'''


@unittest.skipUnless(sys.platform.startswith('linux') and shutil.which('tmux'), 'the Secret Service and tmux: Linux')
class KeyringTest(CodexBase):
    def setUp(self):
        super().setUp()
        sweep = subprocess.Popen([sys.executable, '-c', SWEEP, str(self.tmp)], stdin=subprocess.PIPE, start_new_session=True)
        self.addCleanup(sweep.communicate, timeout=20)
        for k in ('PATH', 'DBUS_SESSION_BUS_ADDRESS'):
            old = os.environ.get(k)
            self.addCleanup(lambda k=k, old=old: os.environ.pop(k, None) if old is None else os.environ.update({k: old}))
        self.tmux = shutil.which('tmux')
        key, self.saw = self.tmp / 'stand-in-keyring', self.tmp / 'saw.json'
        key.write_text(SECRET)
        b = self.tmp / 'bin'
        (b / 'secret-tool').write_text(SECRET_TOOL % (sys.executable, BUS, str(key)))
        (b / 'codex').write_text(CODEX % (sys.executable, str(self.saw), str(key), str(self.saw), str(self.saw)))
        (b / 'secret-tool').chmod(0o755)
        os.environ.update(PATH=f'{b}{os.pathsep}{os.environ["PATH"]}', SB_TMUX_EXE=self.tmux, DBUS_SESSION_BUS_ADDRESS=BUS)
        self.sb.KEYCHAIN = None
        self.add(auth='api_key')

    def tm(self, *args, env=None):
        return subprocess.run(self.sb.codex_tmux(*args), capture_output=True, text=True, timeout=20, env=env,
                              stdin=subprocess.DEVNULL)

    def start_and_see(self, before):
        hold = {k: v for k, v in os.environ.items() if k != 'DBUS_SESSION_BUS_ADDRESS'}
        if before:
            self.tm('new-session', '-d', '-s', 'hold', 'sleep 60', env=hold)
        calls = []

        def run(argv, **kw):
            calls.append((argv, kw.get('env') or {}))
            return subprocess.run(argv, **kw)
        r = self.sb.codex_start({'verb': 'start', 'agent': 'codex', 'folder': 'proj', 'prompt': 'hi'}, NOW, runner=run,
                                trust=lambda home, folder: None, wait_sid=0)
        run_id = json.loads((self.tmp / 'sbhome' / 'queue' / f'{r["job"]}.result.json').read_text())['bg_id']
        if not before:  # what tmux holds, asked while the chat may still be there
            calls.append((['show-environment'], {'out': self.tm('show-environment', '-g').stdout}))
        end = time.monotonic() + 30
        while not self.saw.exists() and time.monotonic() < end and 'error' not in (self.sb.codex_run_get(run_id) or {}):
            time.sleep(0.1)
        self.assertTrue(self.saw.exists(), self.sb.codex_run_get(run_id).get('error'))
        saw = json.loads(self.saw.read_text())
        self.assertTrue(saw['key_ok'])
        self.assertNotIn(SECRET, json.dumps([saw, calls]))
        self.assertNotIn(SECRET, self.tm('show-environment', '-g').stdout)
        for p in (self.tmp / 'sbhome').rglob('*'):  # records, logs, tmux's config
            if p.is_file():
                self.assertNotIn(SECRET.encode(), p.read_bytes(), p.name)

    def test_a_chat_starts_with_the_key_in_the_secret_service(self):
        self.start_and_see(before=False)

    def test_also_in_a_tmux_that_ran_from_before(self):
        self.start_and_see(before=True)


if __name__ == '__main__':
    unittest.main()
