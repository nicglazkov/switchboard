"""The server's side of code changes and pull requests (server/changes.py)."""
import json, sys, threading, time, unittest, urllib.error, urllib.parse, urllib.request
from pathlib import Path
from tempfile import mkdtemp
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'server'))
import changes, fleet, server  # noqa: E402
from tests.helpers import until
from tests.test_server import MACH, sess  # noqa: E402

A, B, C = (x * 8 + '-1111-2222-3333-444444444444' for x in 'abc')
GIT = {'branch': 'feat/cart'}
ID, SHOP = '0123456789ab', '/work/shop'
SEEN = {'github': 'acme/shop', 'from': 'acme/shop:feat/cart', 'branch': 'feat/cart', 'base': 'main', 'head': 'f' * 40, 'account': 'octocat'}
URL = 'https://github.com/acme/shop/pull/7'
PR = {'number': 7, 'url': URL, 'title': 'Cart', 'state': 'open', 'draft': False, 'review': 'needed', 'conflicts': False, 'base': 'dev',
      'checks': {'state': 'running', 'passed': 1, 'failed': 0, 'running': 1, 'skipped': 0, 'items': [{'name': 'tests', 'state': 'running'}]}}


class Computer:
    def __init__(self):
        self.calls, self.hold, self.inside, self.most = [], None, 0, 0
        self.entered, self.lock = threading.Event(), threading.Lock()
        self.features = ['changes']
        self.pr = {'ok': True, 'sid': A, 'repo': True, 'checkout': ID, 'branch': GIT['branch'], 'gh': 'ok', 'pr': PR, 'folders': [SHOP]}
        self.opened = {'ok': True, 'opened': True, 'checkout': ID, 'branch': GIT['branch'], 'pr': PR, 'folders': [SHOP]}
        now = time.time()
        self.rows = [sess(A, mtime=now, kind='background', status='idle', cwd=SHOP, git=dict(GIT, junk=1)), sess(B, mtime=now, kind='background', status='busy', cwd=SHOP, git=GIT),
                     sess(C, mtime=now, cwd=SHOP, git=GIT)]

    def __call__(self, target, req, timeout):
        if req['verb'] == 'list':
            return {'ok': True, 'sessions': self.rows if target == 'me@x' else [], 'features': self.features, 'agents_ok': True}
        self.calls.append(req)
        with self.lock:
            self.inside += 1
            self.most = max(self.most, self.inside)
        if self.hold:
            self.entered.set()
            if not self.hold.wait(30):
                raise AssertionError("Request was never released")
        with self.lock:
            self.inside -= 1
        if req['verb'] == 'pr':
            return self.pr
        if req['verb'] == 'pr_again':
            return {'ok': True, 'gh': self.pr['gh'], 'pr': self.pr['pr']}
        if req['verb'] == 'pr_open':
            return self.opened
        return {'ok': True, 'repo': True, 'checkout': ID, 'folders': [SHOP], 'echo': req}


class ServerChangesTest(unittest.TestCase):
    def setUp(self):
        self.t, self.state = Computer(), Path(mkdtemp())
        self.make()
        self.httpd = server.make_server('127.0.0.1', 0, self.app)
        self.port = self.httpd.server_address[1]
        threading.Thread(target=self.httpd.serve_forever, daemon=True).start()
        self.addCleanup(self.httpd.server_close)
        self.addCleanup(self.httpd.shutdown)

    def make(self):
        self.app = server.App(fleet.Fleet(MACH, self.t), state_dir=self.state, web_dir=Path(__file__).resolve().parents[1] / 'server' / 'web',
                              pusher=lambda *a: None, guard_delay=0.05)
        self.app.fleet.poll()
        self.ch = self.app.feat.changes

    def req(self, path, body=None):
        h = {'Host': f'127.0.0.1:{self.port}'}
        if body is not None:
            h.update({'Content-Type': 'application/json', 'X-Switchboard': '1'})
        r = urllib.request.Request(f'http://127.0.0.1:{self.port}{path}', data=None if body is None else json.dumps(body).encode(), headers=h)
        try:
            with urllib.request.urlopen(r, timeout=10) as resp:
                return resp.status, json.loads(resp.read())
        except urllib.error.HTTPError as e:
            return e.code, json.loads(e.read())

    def row(self, sid=A):
        return next(s for m in self.app.sessions(all=True)['machines'] for s in m['sessions'] if s['sid'] == sid)

    def test_the_list_and_one_file(self):
        st, r = self.req(f'/api/changes/desk/{A}')
        self.assertEqual((st, r['echo']), (200, {'verb': 'changes', 'sid': A, 'scope': 'all', 'folders': [SHOP]}))
        self.assertEqual([x['sid'] for x in r['shared'] if 'sid' in x] + [x for x in r['shared'] if 'hidden' in x], [B])
        q = urllib.parse.urlencode({'path': 'a b/ü.txt', 'old': 'x.txt', 'scope': 'uncommitted'})
        st, r = self.req(f'/api/changes/desk/{A}/file?{q}')
        self.assertEqual(r['echo'], {'verb': 'change_diff', 'sid': A, 'scope': 'uncommitted', 'path': 'a b/ü.txt', 'old': 'x.txt'})
        for bad in (f'/api/changes/desk/{A}/file', f'/api/changes/desk/{A}?scope=x', f'/api/changes/nope/{A}', f'/api/changes/desk/{A}/file?path=' + 'x' * 5000):
            self.assertEqual(self.req(bad)[0], 400, bad[:60])
        self.assertEqual(self.req('/api/changes/desk/not-a-chat')[0], 404)

    def test_an_older_helper_asks_for_an_update(self):
        self.t.features = []
        self.app.fleet.poll()
        for path in (f'/api/changes/desk/{A}', f'/api/pr/desk/{A}'):
            self.assertEqual(self.req(path)[0], 409)
        self.assertEqual(self.t.calls, [])

    def test_the_board_says_the_branch_who_shares_it_and_the_pull_request(self):
        self.assertEqual(self.row()['git'], dict(GIT, shared=1))
        self.assertEqual(self.row(C)['git'], GIT)  # not running: it changes nothing there now
        self.assertEqual(self.req(f'/api/pr/desk/{A}')[1]['pr'], PR)
        said = {'number': 7, 'url': URL, 'title': 'Cart', 'state': 'open', 'draft': False, 'review': 'needed', 'conflicts': False, 'checks': 'running'}
        self.assertEqual(self.row(B)['git']['pr'], said)
        self.assertEqual(self.req(f'/api/changes/desk/{A}')[1]['echo']['base'], 'dev')
        self.make()  # a restart
        self.assertEqual(self.row()['git']['pr'], said)
        self.t.rows[0]['git'] = dict(GIT, branch='other')
        self.app.fleet.poll()
        self.assertNotIn('pr', self.row()['git'])

    def test_the_answer_stands_for_a_moment_and_a_failure_forgets_nothing(self):
        self.ch.pr('desk', A)
        self.ch.pr('desk', A)
        self.assertEqual(len(self.t.calls), 1)
        self.t.pr = dict(self.t.pr, pr=None, gh='slow')
        self.ch.pr('desk', A, fresh=True)
        self.assertIn('pr', self.row()['git'])
        self.t.pr = dict(self.t.pr, gh='ok')
        self.ch.pr('desk', A, fresh=True)
        self.assertNotIn('pr', self.row()['git'])

    def test_an_open_one_is_looked_at_again_once_for_a_checkout(self):
        now = time.time()
        self.ch.pr('desk', A)
        self.assertEqual(self.ch.due(now + 10), [])
        self.assertEqual(len(self.ch.due(now + changes.PR_RUNNING + 5)), 1)
        self.ch.clock = lambda: now + changes.PR_RUNNING + 5
        self.t.pr = dict(self.t.pr, pr=dict(PR, state='merged'))
        self.ch.after_poll()
        for _ in range(100):
            if self.row()['git']['pr']['state'] == 'merged' and not self.ch.looking:
                break
            time.sleep(0.02)
        self.assertEqual(self.row()['git']['pr']['state'], 'merged')
        self.assertEqual(self.t.calls[-1], {'verb': 'pr_again', 'sid': A, 'github': 'acme/shop', 'number': 7}, 'nothing in the folder is opened for it')
        self.assertEqual(self.ch.due(now + 90_000), [])

    def test_opening_one(self):
        body = dict(SEEN, machine='desk', sid=A, title='Cart', body='Why', draft=True, extra=1)
        st, r = self.req('/api/pr', body)
        self.assertEqual((st, r['pr']['number']), (200, 7))
        self.assertEqual(self.t.calls[-1], dict(SEEN, verb='pr_open', sid=A, title='Cart', body='Why', draft=True, folders=[SHOP]))
        self.assertEqual(self.row()['git']['pr']['number'], 7)
        self.t.opened = {'ok': True, 'opened': False, 'need': 'push', 'pushed': 'no', 'text': 'Push first.'}
        st, r = self.req('/api/pr', body)
        self.assertEqual((st, r['need'], r['pushed'], r['error']), (409, 'push', 'no', 'Push first.'))
        self.t.opened = {'ok': True, 'opened': False, 'need': 'look', 'text': 'This changed.'}
        st, r = self.req('/api/pr', body)
        self.assertEqual((st, r['need'], r['error']), (409, 'look', 'This changed.'))
        n = len(self.t.calls)
        for k in SEEN:
            self.assertEqual(self.req('/api/pr', {x: v for x, v in body.items() if x != k})[0], 400, k)
        for bad in (dict(body, sid='x'), dict(body, title=''), dict(body, title=5), dict(body, body='x' * 70_000), dict(body, machine='nope')):
            self.assertEqual(self.req('/api/pr', bad)[0], 400)
        self.assertEqual(len(self.t.calls), n)

    def test_one_computer_works_on_two_at_most(self):
        self.t.hold = threading.Event()
        was, changes.WAIT_S = changes.WAIT_S, 0.2
        self.addCleanup(setattr, changes, 'WAIT_S', was)
        got = []
        ts = [threading.Thread(target=lambda: got.append(self.req(f'/api/changes/desk/{A}')[0])) for _ in range(4)]
        for t in ts:
            t.start()
        rows = []
        board = threading.Thread(target=lambda: rows.append(self.row()))
        try:
            until(lambda: got.count(503) == 2 and self.t.inside == 2, 'two refused and two active requests', secs=10)
            board.start()
            board.join(3)
            self.assertTrue(rows, 'the board waited for held requests')
        finally:
            self.t.hold.set()
            if board.ident is not None:
                board.join(10)
            for t in ts:
                t.join(10)
        self.assertEqual((sorted(got), self.t.most), ([200, 200, 503, 503], 2))

    def test_the_same_pull_request_is_not_opened_twice_at_once(self):
        self.t.hold = threading.Event()
        body, got = dict(SEEN, machine='desk', sid=A, title='Cart'), []
        t = threading.Thread(target=lambda: got.append(self.req('/api/pr', body)[0]))
        t.start()
        try:
            self.assertTrue(self.t.entered.wait(10))
            self.assertEqual(self.req('/api/pr', dict(body, sid=B))[0], 409)  # the same checkout
        finally:
            self.t.hold.set()
            t.join(10)
        self.assertEqual(got, [200])


if __name__ == '__main__':
    unittest.main()
