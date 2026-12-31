"""One message followed from the phone's request to the chat (server/taptrace.py, sb.py traced)."""
import contextlib, io, json, os, subprocess, sys, threading, time, unittest, urllib.error, urllib.request
from pathlib import Path
from tempfile import mkdtemp
from tests.helpers import ROOT, until
from tests import test_answer_server as base
from tests.test_server_jobs import SID
import taptrace

CLAUDE = r"""#!%s
import json, os, sys, tty
if 'agents' in sys.argv:
    print(json.dumps([dict(sessionId=%r, id='c03ef0d9', kind='background', status='idle', cwd='/')]))
    sys.exit()
if 'attach' not in sys.argv:
    sys.exit(1)
tty.setraw(0)
paint = lambda s: os.write(1, ('\x1b[?2004h\x1b[2J\x1b[H' + s).encode())
box = '────────\r\n❯ {}\r\n────────\r\n  ? for shortcuts'
look = os.path.join(os.path.dirname(sys.argv[0]), 'look')
if os.path.exists(look):  # something hides the box, or somebody's draft is in it
    paint(open(look, encoding='utf-8', newline='').read())
    os.read(0, 9)
    sys.exit()
paint(box.format(''))
got = b''
while not got.endswith(b'\x1b[201~'):
    got += os.read(0, 99)
text = got[6:-6].decode()
paint(box.format(text))
os.read(0, 1)
with open(%r, 'a') as f:
    f.write(json.dumps(dict(type='user', sessionId=%r, message=dict(role='user', content=text))) + '\n')
os.read(0, 1)
"""


class RealHelper(base.Chat):
    '''The list is made up, and a message goes to the real sb.py in a process of its own with a stand-in Claude Code.'''
    env = None

    def __call__(self, target, req, timeout):
        r = super().__call__(target, req, timeout)
        if req['verb'] != 'busy_send' or not self.env:
            return r
        p = subprocess.run([sys.executable, str(ROOT / 'agent' / 'sb.py'), 'rpc'], input=json.dumps(req).encode(), env=self.env,
                           stdout=subprocess.PIPE, timeout=60)
        self.answer = json.loads(p.stdout)
        return dict(self.answer)


class TapTraceTest(unittest.TestCase):
    make, wait = base.AnswerServerTest.make, base.AnswerServerTest.wait

    def app(self, on=True, real=False):
        self.home = Path(mkdtemp())
        app = self.make(RealHelper(kind='background', status='idle'))
        app._poll_soon = lambda *a, **k: None
        self.m.features += ['busy_send', 'idle_send']
        app.fleet.poll()
        self.m.said['busy'] = dict(status='idle', live=True, commands=['watch'])
        self.m.said['busy_send'] = dict(delivery='sent')
        self.dir = self.state / 'trace'
        if on:
            self.command('on')
        if real:
            chat, exe = self.home / 'claude' / 'projects' / '-' / f'{SID}.jsonl', self.home / 'bin' / 'claude'
            for f in (chat, exe):
                f.parent.mkdir(parents=True)
            chat.write_text(json.dumps(dict(type='user', sessionId=SID, cwd='/', message=dict(role='user', content='Old'))) + '\n')
            exe.write_text(CLAUDE % (sys.executable, SID, str(chat), SID), encoding='utf-8')
            exe.chmod(0o755)
            self.m.env = dict(os.environ, HOME=str(self.home), SB_HOME=str(self.home / 'sb'), SB_CLAUDE_DIR=str(self.home / 'claude'),
                              PATH=f'{exe.parent}:/usr/bin:/bin', SWITCHBOARD_HUB_URL='http://127.0.0.1:1')
        return app

    def command(self, *a):
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            taptrace.main(list(a), self.dir)
        return out.getvalue()

    def send(self, app, tap=None, n='a'):
        body = dict(machine='desk', sid=SID, text='Secret words', id='message-' + n, wake=True)
        out = app.trace.request('/api/message', tap, lambda: app.post('/api/message', body, base.APP))
        return out['job'], self.wait(app, out['job'])

    def test_off_it_changes_nothing(self):
        app = self.app(on=False)
        self.assertEqual(self.send(app, 'ab' * 8)[1]['state'], 'done')
        sent, = self.m.got('busy_send')
        self.assertNotIn('trace', sent)
        self.assertFalse(self.dir.exists())
        self.command('on')
        os.utime(self.dir / 'on', (0, time.time() - 15 * 86400))  # forgotten: it ends by itself
        self.assertFalse(app.trace.on())

    def test_an_old_helper_and_a_phone_without_an_id(self):
        app = self.app()
        jid, job = self.send(app)
        self.assertEqual(job['state'], 'done')
        steps = [r['step'] for r in taptrace.trips(taptrace.load(self.dir))[jid]]
        self.assertEqual(steps[0], 'request')
        self.assertIn('helper_call', steps)
        self.assertNotIn('helper_done', steps)

    def test_a_broken_answer_or_a_folder_that_cannot_be_written_does_not_stop_the_message(self):
        for bad in (dict(trace='x'), dict(trace=[None, dict(at='x'), dict(at=1, step=['y']), dict(at=1, step='z', id=5, sent=2, **{'self': 1})])):
            app = self.app()
            self.m.said['busy_send'].update(bad)
            self.assertEqual(self.send(app)[1]['state'], 'done')
        app = self.app()
        (self.dir / time.strftime('%Y%m%d.jsonl')).mkdir()
        self.assertEqual(self.send(app)[1]['state'], 'done')

    @unittest.skipIf(os.name == 'nt', 'the stand-in needs a Unix terminal')
    def test_the_whole_way_with_the_real_helper(self):
        app, tap = self.app(real=True), 'ab' * 8
        jid, job = self.send(app, tap)
        self.assertEqual(job['state'], 'done')
        app.ping(dict(machine='desk', session_id=SID, why='prompt'))
        app.ping(dict(machine='desk', session_id=SID, why='stop'))
        app.ping(dict(machine='desk', session_id=SID, why='stop'))  # a later turn is not this message's
        self.assertNotIn('trace', json.dumps(app.jobs))
        rows = taptrace.trips(taptrace.load(self.dir))[jid]
        steps = [r['step'] for r in rows]
        self.assertEqual([s for s in steps if s.startswith('claude_')], ['claude_prompt', 'claude_stop'])
        self.assertLess(steps.index('helper_got'), steps.index('typed'))
        done = next(r for r in rows if r['step'] == 'helper_done')
        self.assertEqual((done['result'], rows[0]['id']), ('sent', tap))
        self.assertGreater(done['ms'], 0)
        seen = self.command('show', tap[:8])
        self.assertIn('typed', seen)
        if os.environ.get('SB_SHOW'):
            print(seen)
        for f in [*self.dir.glob('*.jsonl'), *(self.home / 'sb').glob('trace-*')]:
            for word in ('Secret', SID, 'desk', 'Lights', str(self.home)):
                self.assertNotIn(word, f.read_text())
        self.assertTrue(list((self.home / 'sb').glob('trace-*.jsonl')))
        self.assertFalse(list((self.home / 'sb').glob('trace-*.tmp')))
        self.assertEqual(self.command('today'), '')

    @unittest.skipIf(os.name == 'nt', 'the stand-in needs a Unix terminal')
    def test_a_refused_message_says_why_each_time(self):
        for look, why in (('Working\r\n  Enter to confirm', 'menu'),
                          ('────────\r\n❯ half a thought\r\n────────\r\n  ? for shortcuts', 'draft')):
            app = self.app(real=True)
            t0, look_file = time.time(), self.home / 'bin' / 'look'
            app.clock = lambda: t0 + 20 * (time.time() - t0)  # its waits between tries pass quickly
            look_file.write_bytes(look.encode())
            out = app.post('/api/message', dict(machine='desk', sid=SID, text='Secret words', id='message-a', wake=True), base.APP)

            def refused():
                rows = taptrace.trips(taptrace.load(self.dir)).get(out['job'], [])
                return [(r['result'], r['why']) for r in rows if r['step'] == 'helper_done' and r['result'] != 'sent']
            until(lambda: len(refused()) > 1, 'two refusals')
            self.assertEqual(set(refused()), {('later', why)})
            look_file.unlink()
            self.assertEqual(self.wait(app, out['job'])['state'], 'done')
            self.assertIn(f'refused {len(refused())}x {why}', self.command('today'))

    def test_a_helpers_clock_is_moved_onto_the_servers(self):
        d = Path(mkdtemp())
        rows = [dict(at=100.0, where='server', id='j1', step='job', what='message'),
                dict(at=102.0, where='server', id='j1', step='helper_call', sent=100.5, ms=1500),
                dict(at=5000.75, where='helper', id='j1', step='helper_got', sent=100.5),
                dict(at=5001.75, where='helper', id='j1', step='helper_done', ms=1000, sent=100.5, result='sent')]
        (d / '1.jsonl').write_text(''.join(json.dumps(r) + '\n' for r in rows))
        self.assertEqual([(r['step'], round(r['at'], 2)) for r in taptrace.load(d)],
                         [('job', 100.0), ('helper_got', 100.75), ('helper_done', 101.75), ('helper_call', 102.0)])

    PHONE = {'Content-Type': 'application/json', 'X-Switchboard': '1', 'User-Agent': 'SwitchboardApp/2'}

    def phone(self, app, peer='127.0.0.1'):
        '''POST /api/trace over HTTP from `peer`: post(body, headers) gives the status.'''
        class From(base.server.make_handler(app)):
            def setup(self):
                super().setup()
                self.client_address = (peer, 50000)
        httpd = base.server.Server(('127.0.0.1', 0), From)
        threading.Thread(target=httpd.serve_forever, daemon=True).start()
        self.addCleanup(httpd.server_close)
        self.addCleanup(httpd.shutdown)

        def post(body, headers=self.PHONE, host='localhost'):
            raw = body if isinstance(body, bytes) else json.dumps(body).encode()
            r = urllib.request.Request(f'http://127.0.0.1:{httpd.server_address[1]}/api/trace', raw, dict(headers, Host=host))
            try:
                with urllib.request.urlopen(r, timeout=5) as resp:
                    return resp.status, json.loads(resp.read())
            except urllib.error.HTTPError as e:
                return e.code, json.loads(e.read())
        return post

    def test_a_phones_lines_need_the_same_sign_in_and_a_server_that_records(self):
        app = self.app()
        body = dict(now=time.time(), lines=[dict(at=time.time(), id='ab' * 8, step='tap', what='send')])
        post = self.phone(app)
        self.assertEqual(post(body, dict(self.PHONE, **{'X-Switchboard': '0'}))[0], 403)
        self.assertEqual(post(body, dict(self.PHONE, **{'User-Agent': 'Mozilla/5.0'}))[0], 403)
        self.assertEqual(post(body, dict(self.PHONE, **{'User-Agent': 'Python-urllib/3.9 SwitchboardApp/2'}))[0], 403)
        self.assertEqual(post(dict(body, by='chat'))[0], 403)
        self.assertEqual(post(body, host='evil.example')[0], 403)
        self.assertEqual(self.phone(app, '203.0.113.9')(body)[0], 403)
        self.assertEqual(taptrace.load(self.dir), [])
        self.assertEqual(post(body), (200, dict(ok=True, took=1)))
        self.command('off')
        self.assertEqual(post(body)[0], 404)
        self.assertEqual(taptrace.load(self.dir), [])

    def test_a_phones_lines_are_limited_and_hold_no_text(self):
        app, now = self.app(), time.time()
        post, ok = self.phone(app), dict(at=now, id='ab' * 8, step='tap')
        self.assertEqual(post(dict(now=now, lines=[ok] * 501))[0], 400)
        self.assertEqual(post(dict(now=now, lines=[ok], pad='x' * 100_000))[0], 413)
        for bad in (b'x', dict(now=now), dict(now='1', lines=[ok]), dict(now=now, lines='x'), b'{"now": NaN, "lines": []}', b'{"now": 1e999, "lines": []}'):
            self.assertEqual(post(bad)[0], 400)
        self.assertEqual(taptrace.load(self.dir), [])
        # A line with a wrong step, id or time is left out whole; a field with words in it, or one nobody asked for, is left out alone.
        lines = [None, 'x', dict(ok, step='Secret words'), dict(ok, step='helper_call'), dict(ok, step=['tap']), dict(ok, id='desk/' + SID), dict(ok, id=5),
                 dict(ok, at='x'), dict(ok, at=True), dict(ok, at=10 ** 400), dict(ok, what='Secret words', why='/home/you/secret', ms='secret', title='secret', where='server'),
                 dict(ok, job=dict(a='secret'), code=[1], ms=12, what='send')]
        self.assertEqual(post(dict(now=now, lines=lines)), (200, dict(ok=True, took=2)))
        rows = taptrace.load(self.dir)
        self.assertEqual([{k: v for k, v in r.items() if k not in ('at', 'id')} for r in rows],
                         [dict(where='phone', step='tap'), dict(where='phone', step='tap', ms=12, what='send')])
        text = ''.join(f.read_text() for f in self.dir.glob('*.jsonl'))
        for word in ('ecret', SID, 'desk'):
            self.assertNotIn(word, text)
        for cmd in ('last', 'today', 'bad'):
            self.command(cmd)

    def test_this_was_bad_shows_the_two_minutes_before_it(self):
        app, tap, now = self.app(), 'ab' * 8, time.time()
        jid, _ = self.send(app, tap)
        phone = now + 500  # its clock is wrong
        line = lambda s, step, id=tap, **kw: dict(at=phone + s, id=id, step=step, **kw)
        body = dict(now=time.time() + 500, lines=[
            line(-300, 'tap', 'cd' * 8, what='chat'), line(-2, 'shown', 'ef' * 8, what='terminal', ms=1700), line(-0.2, 'tap', what='send'),
            line(-0.1, 'bubble_shown', ms=100), line(1, 'bad', '12' * 8)])
        self.assertEqual(app.post('/api/trace', body, base.APP), dict(ok=True, took=5))
        out = self.command('bad')
        self.assertIn(jid, out)
        self.assertLess(out.index('tap'), out.index('request'))
        self.assertIn('terminal 1.7 s on the phone', out)
        self.assertNotIn('cd' * 8, out)
        self.assertIn('terminal 1.7 s on the phone', self.command('today'))
        self.assertIn('"This was bad"', self.command('today'))

    def test_a_phones_clock_is_lined_up_by_its_request(self):
        d = Path(mkdtemp())
        rows = [dict(at=100.0, where='server', id='ab' * 8, step='request', what='message'),
                dict(at=100.2, where='server', id='ab' * 8, step='reply', ms=200, code=200, job='s-0123456789ab'),
                dict(at=102.2, where='server', id='ab' * 8, step='reply', ms=200, code=200),  # (the phone's line about it isn't here yet)
                dict(at=899.0, where='phone', id='ab' * 8, step='tap', ahead=799.8),
                dict(at=900.5, where='phone', id='ab' * 8, step='reply_in', ms=1000, code=200, ahead=799.8)]
        (d / '1.jsonl').write_text(''.join(json.dumps(r) + '\n' for r in rows))
        self.assertEqual([(r['step'], round(r['at'], 2)) for r in taptrace.load(d)],
                         [('tap', 99.1), ('request', 100.0), ('reply', 100.2), ('reply_in', 100.6), ('reply', 102.2)])


if __name__ == '__main__':
    unittest.main()
