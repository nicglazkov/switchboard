"""Nothing Switchboard starts stays when its job is done (issue 266), and nothing the user or Claude started is ended.

These run the real helper as its own processes, against a stand-in `claude` whose chats only sleep. Every
process carries this test's own word in its environment, so what is left over is counted, not guessed."""
import json, os, re, shutil, signal, subprocess, sys, tempfile, time, unittest
from pathlib import Path
from tests.helpers import ROOT

CHATS, WITH_TOOLS = 100, 5  # every fifth chat runs the switchboard MCP server too, as every real chat does

FAKE_CLAUDE = r'''#!%(python)s -IS
import json, os, signal, subprocess, sys
a, d = sys.argv[1:], os.environ['FAKE_CHATS']
null = subprocess.DEVNULL
def rows():
    for n in sorted(os.listdir(d)):
        with open(os.path.join(d, n)) as f:
            yield n, int(f.read())
if '--bg' in a:
    bg = os.urandom(4).hex()
    r, w = os.pipe()
    # not the system's sleep: macOS hides the environment of its own programs, and these are counted by it
    p = subprocess.Popen([sys.executable, '-IS', '-c', 'import time; time.sleep(900)'], stdin=null, stdout=w, stderr=null, start_new_session=True)
    os.close(w)
    if 'tools' in a[a.index('--name') + 1]:
        subprocess.Popen([sys.executable, os.environ['FAKE_SB'], 'mcp'], stdin=r, stdout=null, stderr=null, start_new_session=True)
    with open(os.path.join(d, bg), 'w') as f:
        f.write(str(p.pid))
    print('  claude stop %%s    stop this session' %% bg)
elif a[:1] == ['agents']:
    print(json.dumps([{'id': n, 'pid': p, 'kind': 'background', 'status': 'idle', 'sessionId': n + '-1111-2222-3333-444444444444'} for n, p in rows()]))
elif a[:1] == ['logs']:
    print('https://claude.ai/code/session_X')
elif a[:1] == ['stop']:
    os.kill(dict(rows())[a[1]], signal.SIGTERM)
    os.unlink(os.path.join(d, a[1]))
    print('stopped ' + a[1])
'''


def until(what, seconds=30, every=0.1):
    end = time.monotonic() + seconds
    while True:
        got = what()
        if got or time.monotonic() > end:
            return got
        time.sleep(every)


@unittest.skipIf(os.name == 'nt', 'no resident launcher on Windows')
class Leftovers(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp()).resolve()
        self.addCleanup(shutil.rmtree, self.tmp, True)
        self.word = f'SB_LEFTOVERS={self.tmp}'
        self.proj, self.chats, self.queue = self.tmp / 'root' / 'proj', self.tmp / 'chats', self.tmp / 'sbhome' / 'queue'
        for d in (self.proj, self.chats, self.queue, self.tmp / 'bin', self.tmp / 'agent', self.tmp / 'home'):
            d.mkdir(parents=True)
        self.py = self.tmp / 'agent' / 'sb.py'
        claude = self.tmp / 'bin' / 'claude'
        claude.write_text(FAKE_CLAUDE % {'python': sys.executable})
        claude.chmod(0o755)
        self.env = {k: v for k, v in os.environ.items() if not k.startswith(('SB_', 'SWITCHBOARD_', 'CLAUDE', 'SSH_', 'ANTHROPIC', 'CODEX', 'OPENAI'))}
        self.env.update(SWITCHBOARD_NO_SCOPE='1', SWITCHBOARD_HUB_URL='http://127.0.0.1:1', SWITCHBOARD_NODE_CONTROL='127.0.0.1:1',
                        HOME=str(self.tmp / 'home'), SB_USER_HOME=str(self.tmp / 'root'), SB_HOME=str(self.tmp / 'sbhome'),
                        SB_ROOT=str(self.tmp / 'root'), SB_CLAUDE_DIR=str(self.tmp / 'home' / '.claude'),
                        SB_CLAUDE_JSON=str(self.tmp / 'home' / '.claude.json'), SB_LEFTOVERS=str(self.tmp),
                        FAKE_CHATS=str(self.chats), FAKE_SB=str(self.py), PATH=f'{self.tmp / "bin"}:{os.environ["PATH"]}')
        self.addCleanup(self.clear)

    def clear(self):
        for pid in self.ours():  # only what carries this test's word
            try:
                os.kill(pid, signal.SIGKILL)
            except OSError:
                pass

    def helper(self, **constants):
        text = (ROOT / 'agent' / 'sb.py').read_text(encoding='utf-8')
        for k, v in constants.items():
            text, n = re.subn(rf'(?m)^{k} = .*$', f'{k} = {v}', text)
            self.assertEqual(n, 1, k)
        if os.environ.get('SB_LOAD_TIMING') == '1':
            # Instrument only this test's disposable launcher. No job data in the timings.
            marker = "if __name__ == '__main__':"
            self.assertIn(marker, text)
            text = text.replace(marker, """
if __name__ == '__main__' and sys.argv[1:2] == ['launcher']:
    def timed(fn):
        def call(*args, **kwargs):
            t = time.monotonic()
            try:
                return fn(*args, **kwargs)
            finally:
                with open(Path(os.environ['FAKE_CHATS']).parent / 'timings', 'a') as f:
                    print(fn.__name__, time.monotonic() - t, file=f)
        return call
    _Turn.take = timed(_Turn.take)
    _run_launch = timed(_run_launch)
    wait_live = timed(wait_live)
    find_url = timed(find_url)
    _run_job = timed(_run_job)
""" + marker)
        self.py.write_text(text, encoding='utf-8')

    def launcher(self, *args, python=sys.executable):
        p = subprocess.Popen([python, str(self.py), 'launcher', *args], env=self.env, cwd=str(self.tmp),
                             stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
        self.addCleanup(p.wait)
        self.addCleanup(p.kill)
        self.assertTrue(until(lambda: self.beat().get('pid') == p.pid), 'the launcher runs')
        return p

    def beat(self):
        try:
            return json.loads((self.queue / '.launcher').read_text())
        except (OSError, ValueError):
            return {}

    def ours(self):
        """{pid: command} of every live process this test started, however far down."""
        out = {}
        if Path('/proc/self/environ').exists():
            for d in Path('/proc').iterdir():
                try:
                    if d.name.isdigit() and self.word.encode() in (d / 'environ').read_bytes().split(b'\0'):
                        out[int(d.name)] = (d / 'cmdline').read_bytes().replace(b'\0', b' ').decode(errors='replace')
                except OSError:
                    pass
            return out
        for line in subprocess.run(['ps', '-A', '-E', '-ww', '-o', 'pid=,command='], capture_output=True, text=True).stdout.splitlines():
            pid, _, cmd = line.strip().partition(' ')
            if f'{self.word} ' in cmd + ' ':
                out[int(pid)] = cmd
        return out

    def ask(self, names):
        for n in names:
            job = {'id': os.urandom(6).hex(), 'verb': 'start', 'cwd': str(self.proj), 'name': n, 'created': time.time()}
            (self.queue / 'new.tmp').write_text(json.dumps(job))
            os.replace(self.queue / 'new.tmp', self.queue / f'{job["id"]}.json')
            yield job['id']

    def start(self, names):
        """Queue chats the way the helper does, wait for them, and give their ids."""
        jobs, got = list(self.ask(names)), {}

        def done():
            for j in jobs:
                if j in got:
                    continue
                try:
                    r = json.loads((self.queue / f'{j}.result.json').read_text())
                except (OSError, ValueError):
                    continue
                if r.get('state') != 'running':
                    got[j] = r
            return len(got) == len(jobs)
        self.assertTrue(until(done, 300), f'{len(got)} of {len(jobs)} chats started')
        self.assertEqual([r for r in got.values() if r['state'] != 'done'], [])
        return [got[j]['bg_id'] for j in jobs]

    def stop(self, bg):
        subprocess.run([str(self.tmp / 'bin' / 'claude'), 'stop', bg], env=self.env, check=True, capture_output=True)

    def test_many_chats_come_and_go_and_nothing_stays(self):
        self.helper()
        p = self.launcher()
        mine, = self.start(['mine tools'])  # a chat nobody stops: it has to be there at the end

        def is_tool(cmd):
            return f'{self.py} mcp' in cmd

        original = int((self.chats / mine).read_text())

        def settled():
            seen = self.ours()
            return seen if original in seen and p.pid in seen and len(seen) == 3 and any(is_tool(cmd) for cmd in seen.values()) else None

        seen = until(settled)
        self.assertTrue(seen, 'the launcher, the chat and its tools: what started it is gone')
        kept = {pid for pid in seen if pid != p.pid}
        timing = self.tmp / 'timings'
        timing.unlink(missing_ok=True)
        began = time.monotonic()
        chats = self.start([f'chat {n}' + (' tools' if n % WITH_TOOLS == 0 else '') for n in range(CHATS)])
        if timing.exists():
            print(f'{CHATS} queued through last receipt {time.monotonic() - began:.3f}s')
            samples = {}
            for line in timing.read_text().splitlines():
                step, duration = line.split()
                samples.setdefault(step, []).append(float(duration))
            for step, values in sorted(samples.items()):
                print(step, len(values), f'mean {1000 * sum(values) / len(values):.1f} ms')
        self.assertEqual(len(set(chats)), CHATS)
        children = {int((self.chats / bg).read_text()) for bg in chats}
        self.assertEqual(len(children), CHATS)

        def all_started():
            seen = self.ours()
            return (children | kept | {p.pid} <= seen.keys()
                    and sum(is_tool(cmd) for cmd in seen.values()) == 1 + CHATS // WITH_TOOLS)

        self.assertTrue(until(all_started), 'each chat and each tool process is visible')
        for bg in chats:
            self.stop(bg)
        self.assertTrue(until(lambda: set(self.ours()) == kept | {p.pid}, 60), f'left over: {self.ours()}')
        self.assertEqual(self.beat()['pid'], p.pid, 'the same process all along')

        def leftovers():
            return [n for n in os.listdir(self.queue) if n.endswith(('.claimed', '.tmp', '.lock'))]
        self.assertTrue(until(lambda: not leftovers()), leftovers())
        self.py.unlink()  # uninstalled
        self.assertEqual(p.wait(timeout=20), 0)
        self.assertFalse((self.queue / '.launcher').exists())
        self.assertEqual(set(self.ours()), kept, 'and the chat nobody stopped still runs')
        self.assertTrue((self.chats / mine).exists())
