"""scripts/public/with-rules-off.py: the key goes first and comes back last, and the rules come back whatever happens. gh is a
stand-in that keeps the rules and the keys in a file."""
import json, os, signal, subprocess, sys, tempfile, time, unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
TOOL = ROOT / 'scripts' / 'public' / 'with-rules-off.py'
HERE = TOOL.exists() and os.name != 'nt'

GH = '''#!%s
import json, os, sys
T = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
state = json.load(open(T + '/state.json'))
a = sys.argv[1:]
assert a[:2] == ['api', '-X'], a
method, path = a[2], a[3].split('?')[0].split('/', 3)[3]
data = json.loads(sys.stdin.read()) if '--input' in a else None
number = int(path.split('/')[1]) if '/' in path else None
kind = path.split('/')[0]
rows = state[kind]
if kind == 'keys' and method == 'GET' and os.path.exists(T + '/late'):
    rows = rows + [{'id': 50, 'title': 'model notes', 'key': 'ssh-ed25519 AAAA', 'read_only': False}]
if method != 'GET':
    what = method + ' ' + kind + (' ' + data['enforcement'] if kind == 'rulesets' else '')
    open(T + '/calls', 'a').write(what + '\\n')
    if what == state.get('slow'):
        import time
        open(T + '/waiting', 'w').close()
        while os.path.exists(T + '/waiting'): time.sleep(0.05)
        state = json.load(open(T + '/state.json')); rows = state[kind]
    if what in state['fail']:
        sys.exit('gh: Bad Gateway (HTTP 502)')
said = None
if method == 'GET':
    said = [{k: v for k, v in r.items() if k != 'bypass_actors'} for r in rows] if number is None else next(r for r in rows if r['id'] == number)
elif method == 'DELETE': state[kind] = [r for r in rows if r['id'] != number]
elif method == 'POST': rows.append(dict(data, id=99, key=data['key']))
else: next(r for r in rows if r['id'] == number).update(data)
json.dump(state, open(T + '/state.json', 'w'))
if said is not None: print(json.dumps(said))
''' % sys.executable
RUN = '''import importlib.util, sys
s = importlib.util.spec_from_file_location('tool', sys.argv[1]); m = importlib.util.module_from_spec(s); s.loader.exec_module(m)
m.PAUSE = 0
sys.exit(m.main(sys.argv[2:]))'''


@unittest.skipUnless(HERE, 'needs the script, which the public copy does not have')
class RulesOffTest(unittest.TestCase):
    def setUp(self):
        t = tempfile.TemporaryDirectory()
        self.addCleanup(t.cleanup)
        self.dir = Path(t.name)
        (self.dir / 'bin').mkdir()
        (self.dir / 'bin' / 'gh').write_text(GH)
        (self.dir / 'bin' / 'gh').chmod(0o755)
        self.env = dict(os.environ, HOME=str(self.dir), T=str(self.dir), PATH=f'{self.dir / "bin"}:{os.environ["PATH"]}')
        self.note = self.dir / '.config' / 'switchboard' / 'rules-off.json'
        rules = [dict(json.loads((ROOT / 'scripts/model-notes/github' / f'{n}.json').read_text()), id=i) for i, n in enumerate(('branches', 'tags', 'notes-branch'), 1)]
        self.write({'rulesets': rules, 'fail': [], 'keys': [
            {'id': 7, 'title': 'model notes', 'key': 'ssh-ed25519 AAAA', 'read_only': False}, {'id': 8, 'title': 'reader', 'key': 'ssh-ed25519 BBBB', 'read_only': True}]})

    def write(self, state):
        (self.dir / 'state.json').write_text(json.dumps(state))

    def state(self, name='state.json'):
        d = json.loads((self.dir / name).read_text())
        return [r['enforcement'] for r in d['rulesets']], sorted(k['title'] for k in d['keys'])

    def change(self, **kw):
        self.write({**json.loads((self.dir / 'state.json').read_text()), **kw})

    def do(self, *args):
        r = subprocess.run([sys.executable, '-c', RUN, str(TOOL), *args], env=self.env, capture_output=True, text=True, timeout=60)
        return r.returncode, r.stdout + r.stderr

    def calls(self):
        f = self.dir / 'calls'
        said = f.read_text().splitlines() if f.exists() else []
        f.unlink(missing_ok=True)
        return said

    BACK = (['active'] * 3, ['model notes', 'reader'])
    OFF = (['disabled', 'disabled', 'active'], ['reader'])

    def test_the_order(self):
        code, out = self.do('--', 'sh', '-c', 'cp "$T/state.json" "$T/during"')
        self.assertEqual((code, self.state('during'), self.state(), self.note.exists()), (0, self.OFF, self.BACK, False), out)
        self.assertEqual(self.calls(), ['DELETE keys', *['PUT rulesets disabled'] * 2, *['PUT rulesets active'] * 2, 'POST keys'])
        self.assertEqual(self.do('--', 'sh', '-c', 'exit 7')[0], 7)
        self.assertEqual(self.state(), self.BACK)

    def until(self, path):
        end = time.monotonic() + 20
        while not path.exists() and time.monotonic() < end:
            time.sleep(0.05)
        self.assertTrue(path.exists())

    def start(self, *command):
        p = subprocess.Popen([sys.executable, '-c', RUN, str(TOOL), '--', *command], env=self.env, stdin=subprocess.DEVNULL,
                             stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        self.addCleanup(lambda: p.poll() is None and (p.kill(), p.wait()))
        return p

    def test_it_is_stopped(self):
        for how in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP, signal.SIGQUIT):
            with self.subTest(how):
                p = self.start('sh', '-c', 'touch "$T/on"; exec sleep 30')
                self.until(self.dir / 'on')
                self.assertEqual(self.state(), self.OFF)
                p.send_signal(how)
                self.assertEqual((p.wait(20), self.state()), (130, self.BACK))
                (self.dir / 'on').unlink()

    def test_the_rules_do_not_come_back(self):
        self.change(fail=['PUT rulesets active'])
        code, out = self.do('--', 'true')
        self.assertEqual((code, 'ARE NOT BACK' in out, self.state()), (1, True, self.OFF), out)
        self.assertNotIn('POST keys', self.calls())
        self.assertEqual(self.do('--', 'touch', str(self.dir / 'ran'))[0], 1)  # not a second one on top
        self.assertFalse((self.dir / 'ran').exists())
        self.change(fail=[])
        self.assertEqual((self.do('--put-back')[0], self.state(), self.note.exists()), (0, self.BACK, False))
        self.assertEqual((self.do('--put-back')[0], self.state()), (0, self.BACK))

    def test_the_key_does_not_go_or_come_back(self):
        self.change(fail=['DELETE keys'])
        code, out = self.do('--', 'touch', str(self.dir / 'ran'))
        self.assertEqual((code, (self.dir / 'ran').exists(), self.state()), (1, False, self.BACK), out)
        self.assertNotIn('PUT rulesets disabled', self.calls())
        self.change(fail=['POST keys'])
        code, out = self.do('--', 'true')
        self.assertEqual((code, 'key is not back' in out, self.state()), (1, True, (['active'] * 3, ['reader'])), out)
        self.change(fail=[])
        self.assertEqual((self.do('--put-back')[0], self.state()), (0, self.BACK))

    def test_put_back_beside_a_run_that_is_going(self):
        self.change(slow='PUT rulesets disabled')
        p = self.start('sh', '-c', 'cp "$T/state.json" "$T/during"')
        self.until(self.dir / 'waiting')
        code, out = self.do('--put-back')
        self.assertEqual((code, 'still going' in out), (1, True), out)
        self.change(slow=None)
        (self.dir / 'waiting').unlink()
        self.assertEqual((p.wait(20), self.state('during'), self.state(), self.note.exists()), (0, self.OFF, self.BACK, False))

    def test_a_key_that_another_computer_added(self):
        self.change(slow='PUT rulesets disabled')
        p = self.start('touch', str(self.dir / 'ran'))
        self.until(self.dir / 'waiting')
        (self.dir / 'late').touch()  # the stand-in shows it from the next question on
        self.change(slow=None)
        (self.dir / 'waiting').unlink()
        self.assertEqual((p.wait(20), (self.dir / 'ran').exists(), self.state()[0]), (1, False, ['active'] * 3))

    def test_after_a_kill_it_can_be_put_back(self):
        p = self.start('sh', '-c', 'touch "$T/on"; exec sleep 5')
        self.until(self.dir / 'on')
        p.kill()
        p.wait()
        self.assertEqual((self.state(), self.do('--', 'true')[0]), (self.OFF, 1))
        self.assertEqual((self.do('--put-back')[0], self.state(), self.note.exists()), (0, self.BACK, False))

    def test_a_half_lifted_one_is_put_back(self):
        self.change(fail=['PUT rulesets disabled'])
        self.assertEqual((self.do('--', 'touch', str(self.dir / 'ran'))[0], self.state(), (self.dir / 'ran').exists()), (1, self.BACK, False))

    def test_not_from_rules_that_are_wrong(self):
        d = json.loads((self.dir / 'state.json').read_text())
        d['rulesets'][1]['bypass_actors'] = [{'actor_type': 'User', 'actor_id': 1}]
        self.write(d)
        code, out = self.do('--', 'true')
        self.assertEqual((code, 'that the file does not' in out, self.calls()), (1, True, []), out)
        self.assertEqual((self.do('--', 'no-such-command')[0], self.do('true')[0]), (1, 2))


if __name__ == '__main__':
    unittest.main()
