"""Search everything that was said (agent/sb.py rpc_search, server/features.py Search). Every chat here is made up."""
import json, os, random, shutil, signal, stat, subprocess, sys, time, unittest
from unittest import mock
from pathlib import Path
if not (Path(__file__).resolve().parents[1] / 'agent' / 'sb.py').is_file():
    raise unittest.SkipTest('Helper source is missing')
from tests.test_codex import SID_X, SID_Y
from tests.test_codex_chats import Chats, ev, meta
from tests.helpers import sb_options
from tests.test_rpc import NOW, _iso
from tests import test_v2_live as v
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'server'))
import server  # noqa: E402

SID_1, SID_2 = '11111111-1111-4222-8333-444444444444', '22222222-1111-4222-8333-444444444444'


def said(who, text, at=0, **kw):
    c = text if who == 'user' else [{'type': 'text', 'text': text}]
    return dict({'type': who, 'uuid': f'{who}{at}', 'timestamp': _iso(NOW - 5000 + at), 'message': {'role': who, 'content': c}}, **kw)


# Start a fresh interpreter before SQLite or Apple's logging can run.
# The fixture paths are inherited from CodexBase, including the shared test index.
SEARCH_CHILD = """
import os, signal, sys, time
from pathlib import Path
from tests.helpers import fresh_sb
sb = fresh_sb(Path(sys.argv[1]))
sb.spawn_search = lambda *args: None
sb.os.nice = lambda n: 0
sb.SEARCH_INLINE = 30
pragmas = sb._search_pragmas
sb._search_pragmas = lambda db: (pragmas(db), db.execute('PRAGMA synchronous=OFF'))
"""


def search_child(tmp, script, *args):
    return subprocess.Popen([sys.executable, '-c', SEARCH_CHILD + script, str(tmp), *map(str, args)],
                            cwd=Path(__file__).resolve().parents[1])


class SearchBase(Chats):
    def setUp(self):
        super().setUp()
        self.spawned = []
        self.sb.spawn_search = lambda *what: self.spawned.append(what)
        self.sb.os.nice = lambda n: 0
        self.sb.SEARCH_INLINE = 30
        self.db = self.tmp / 'x'
        pragmas = self.sb._search_pragmas  # the same writes, without waiting for the disk
        self.sb._search_pragmas = lambda db: (pragmas(db), db.execute('PRAGMA synchronous=OFF'))

    def chat(self, sid, rows, at=NOW - 60, cwd=None, mode='wb', project='p1'):
        p = self.cdir / 'projects' / project / f'{sid}.jsonl'
        p.parent.mkdir(parents=True, exist_ok=True)
        with open(p, mode) as f:
            f.write(b''.join(json.dumps(dict(r, cwd=cwd or self.cwd)).encode() + b'\n' for r in rows))
        os.utime(p, (at, at))
        return p

    def find(self, q, ok=True, **kw):
        r = self.sb.rpc(dict({'verb': 'search', 'q': q}, **kw), NOW, agents=[])
        self.assertEqual(r['ok'], ok, r)
        return r

    def sids(self, q, **kw):
        return [c['sid'] for c in self.find(q, **kw)['chats']]


class HelperSearch(SearchBase):
    def test_acp_messages_keep_positions_and_follow_agent_settings(self):
        for i, agent in enumerate(('antigravity', 'opencode', 'copilot')):
            with self.subTest(agent=agent), mock.patch.object(self.sb, 'AGENT_FEATURES', (*self.sb.AGENT_FEATURES, agent)):
                key = self.sb.acp_who(agent).key
                sb_options(self.sb, **{key: True})
                sid = v.sid(40 + i)
                folder = self.sb._acp_dir(agent)
                folder.mkdir(parents=True, exist_ok=True)
                record = folder / (sid + '.json')
                record.write_text(json.dumps(dict(sid=sid, account=agent, cwd=str(self.cwd), name='Menu')))
                path = record.with_suffix('.jsonl')
                rows = [dict(k=k, text=t, ts=NOW - 10 + n) for n, (k, t) in enumerate([
                    ('user', 'check petals'), ('think', 'silentword'), ('tool', 'outputword'), ('text', 'petals ready')])]
                path.write_bytes(b''.join(json.dumps(row).encode() + b'\n' for row in rows))
                chat, = self.find('petals', agent=agent)['chats']
                self.assertEqual((chat['agent'], chat['sid'], chat['count']), (agent, sid, 2))
                self.assertEqual(self.sids('silentword'), [])
                self.assertEqual(self.sids('outputword'), [])
                self.assertEqual(self.sids('petals', agent='codex'), [])
                for hit in chat['hits']:
                    items = self.rpc('transcript', sid, at=hit['o'])['items']
                    self.assertTrue(any(x['o'] == hit['o'] and 'petals' in x.get('text', '') for x in items))
                with path.open('ab') as f:
                    f.write(b'{"k":"text","text":"petals again"}\n')
                self.assertEqual(self.find('petals', agent=agent)['chats'][0]['count'], 3)
                sb_options(self.sb, **{key: False})
                self.assertEqual(self.sids('petals', agent=agent), [])
                record.unlink()
                sb_options(self.sb, **{key: True})
                self.assertEqual(self.sids('petals', agent=agent), [])


    def test_old_index_backfills_reply_without_duplicating_text(self):
        import sqlite3
        p = self.chat(SID_1, [said('user', 'setup ' * 4000), said('assistant', 'Please run /login', 1)])
        self.find('setup')
        db = sqlite3.connect(self.sb.search_dir() / 'said.db')
        try:
            count = db.execute('SELECT n FROM files').fetchone()
            db.execute("DELETE FROM meta WHERE k LIKE 'reply:%'")
            db.commit()
            self.find('setup')
            self.assertEqual(self.sb._indexed_reply(p, db), 1)
            self.assertEqual(db.execute('SELECT n FROM files').fetchone(), count)
        finally:
            db.close()

    def test_large_skipped_user_record_before_refusal(self):
        p = self.chat(SID_1, [said('user', 'setup ' * 4000), said('assistant', 'Please run /login', 1)])
        with mock.patch.object(self.sb, 'SEARCH_LINE', 1024):
            self.find('login')
        with self.sb._reply_index() as db:
            self.assertEqual(self.sb._indexed_reply(p, db), 1)

    def test_codex_refusal_in_two_records(self):
        refusal = 'Please run /login'
        event = dict(type='event_msg', payload=dict(type='agent_message', message=refusal))
        response = dict(type='response_item', payload=dict(type='message', role='assistant', content=refusal))
        state = 0
        for row in (event, response):
            state = self.sb._first_reply(state, json.dumps(row).encode(), True)
        self.assertEqual(state, 1)
        response['payload']['content'] = 'Ready'
        self.assertEqual(self.sb._first_reply(state, json.dumps(response).encode(), True), 2)

    def test_first_reply_after_large_context_and_later_recovery(self):
        p = self.chat(SID_1, [said('user', 'setup ' * 4000), said('assistant', 'Please run /login', 1)])
        self.find('setup')
        def indexed():
            with self.sb._reply_index() as db:
                return self.sb._indexed_reply(p, db)
        self.assertEqual(indexed(), 1)
        self.chat(SID_1, [said('assistant', 'Ready now', 2)], mode='ab', at=NOW)
        self.assertIsNone(indexed())
        self.find('Ready')
        self.assertEqual(indexed(), 2)

    def test_finds_what_was_said_and_opens_the_chat_there(self):
        tool = {'type': 'assistant', 'uuid': 't', 'timestamp': _iso(NOW), 'message': {'role': 'assistant', 'content': [
            {'type': 'tool_use', 'id': 'x', 'name': 'Bash', 'input': {'command': 'echo pelican'}}]}}
        out = said('user', '', 1)
        out['message']['content'] = [{'type': 'tool_result', 'tool_use_id': 'x', 'content': [{'type': 'text', 'text': 'pelican'}]}]
        rows = [said('user', 'Plan the garden'), tool, out] + [said('assistant', f'Filler {i} ' + 'lorem ' * 300, 10 + i) for i in range(900)]
        rows[400] = said('assistant', 'Plant the marigold bulbs in October.', 400)
        self.chat(SID_1, rows)
        self.assertEqual(self.sids('pelican'), [], 'tools and their output are not in it')
        c = self.find('MARIG bulbs')['chats'][0]
        self.assertEqual((c['sid'], c['agent'], c['title'], c['folder'], c['count'], c['last']),
                         (SID_1, 'claude', 'Plan the garden', 'proj', 1, NOW - 4600))
        h = c['hits'][0]
        self.assertEqual((h['who'], [p for p, hit in h['parts'] if hit]), ('agent', ['marigold', 'bulbs']))
        r = self.rpc('transcript', SID_1, at=h['o'])
        i = next(i for i, x in enumerate(r['items']) if x['o'] == h['o'])
        self.assertEqual(r['items'][i]['text'], 'Plant the marigold bulbs in October.')
        self.assertTrue(i > 5 and r['more'] and r['newer'], 'what came before it is there too')
        self.assertNotIn('working', r)
        seen = [x['text'] for x in r['items']]
        while r.get('newer'):  # on to the end, nothing twice and nothing missed
            before = r['end']
            r = self.rpc('transcript', SID_1, **{'from': before})
            self.assertGreater(r['end'], before)
            self.assertLessEqual(len(seen) + len(r['items']), len(rows))
            seen += [x['text'] for x in r['items']]
        first = rows.index(next(x for x in rows if x['type'] == 'assistant' and x['message']['content'][0].get('text', '').strip() == seen[0]))
        self.assertEqual(seen, [x['message']['content'][0]['text'].strip() for x in rows[first:]])
        self.assertIn('working', r)

    @unittest.skipUnless(os.environ.get('SB_SEARCH_SCALE') == '1', 'opt-in full transcript search rehearsal')
    def test_thousand_chats_open_every_hit(self):
        expected = {}
        for n in range(1000):
            sid = f'{n:08x}-1111-4222-8333-444444444444'
            expected[sid] = {f'needle question {n}', f'needle answer {n}'}
            self.chat(sid, [said('user', 'First'), said('user', f'needle question {n}', 1),
                            said('assistant', f'needle answer {n}', 2), said('assistant', 'Last', 3)])
        self.assertEqual(self.find('needle')['total'], 1000)
        cursor, seen, times = {}, set(), []
        while True:
            start = time.perf_counter()
            page = self.find('needle', limit=100, **cursor)
            times.append(time.perf_counter() - start)
            self.assertTrue(page['chats'])
            for c in page['chats']:
                sid = c['sid']
                self.assertNotIn(sid, seen)
                seen.add(sid)
                opened = set()
                for hit in c['hits']:
                    r = self.rpc('transcript', sid, at=hit['o'])
                    text = next(x['text'] for x in r['items'] if x['o'] == hit['o'])
                    self.assertEqual(''.join(t for t, _ in hit['parts']), text)
                    opened.add(text)
                self.assertEqual(opened, expected[sid])
            if not page['more']:
                break
            last = page['chats'][-1]
            cursor = dict(before=last['last'], after=last['sid'])
        self.assertEqual(seen, set(expected))
        print(f'1000 chats, 2000 hits opened, slowest indexed page {max(times)*1000:.1f} ms')

    def test_a_message_longer_than_a_window_still_opens(self):
        big = 'x' * 700_000 + ' zebra'
        self.chat(SID_1, [said('user', 'hi'), said('assistant', big, 5), said('assistant', 'after', 6)])
        o = self.find('hi')['chats'][0]['hits'][0]['o']
        self.assertEqual(o, 0)
        r = self.rpc('transcript', SID_1, at=len(json.dumps(dict(said('user', 'hi'), cwd=self.cwd))) + 1)
        self.assertTrue(any(x['text'].endswith('zebra') for x in r['items'] if x['k'] == 'text'))

    def test_a_message_typed_while_claude_worked_is_found(self):
        def queued(text, at, **a):
            return {'type': 'attachment', 'uuid': f'q{at}', 'timestamp': _iso(NOW - 5000 + at), 'attachment': dict(
                {'type': 'queued_command', 'commandMode': 'prompt', 'origin': {'kind': 'human'}, 'prompt': text}, **a)}
        self.chat(SID_1, [
            said('user', 'Plan the garden'), said('assistant', 'On it', 1),
            queued('Leave room for the marigold', 2),
            queued([{'type': 'text', 'text': 'and a zinnia'}], 3),
            queued('marigold from another chat', 4, origin={'kind': 'peer', 'from': 'x'}),
            queued('<task-notification>marigold</task-notification>', 5, commandMode='task-notification'),
            queued('marigold reminder', 6, isMeta=True)])
        now, self.sb.SEARCH_V, self.sb._SAID_CLAUDE = (self.sb.SEARCH_V, self.sb._SAID_CLAUDE), 2, self.sb.re.compile(rb'"type"\s*:\s*"(?:text|user)"')
        self.assertEqual((self.sids('garden'), self.sids('marigold')), ([SID_1], []), 'as the index was before')
        self.sb.SEARCH_V, self.sb._SAID_CLAUDE = now
        c = self.find('marigold')['chats'][0]
        self.assertEqual((c['count'], c['last'], c['hits'][0]['who']), (1, NOW - 4998, 'you'))
        self.assertEqual((self.find('zinnia')['chats'][0]['count'], self.find('garden')['chats'][0]['count']), (1, 1))
        o = c['hits'][0]['o']
        self.assertEqual([x['text'] for x in self.rpc('transcript', SID_1, at=o)['items'] if x['o'] == o], ['Leave room for the marigold'])

    def test_codex_chats_scripts_and_filters(self):
        self.write([meta(SID_X, self.cwd), ev('user_message', 1, message='Water the ferns'), ev('agent_message', 2, message='Ferns watered.')])
        self.chat(SID_1, [said('user', 'Ferns again'), said('assistant', 'Sure', 1)], cwd=str(self.root))
        self.chat(SID_2, [said('user', 'ferns by script', entrypoint='sdk-cli')])
        self.assertEqual(self.sids('ferns'), [SID_X, SID_1])
        self.assertEqual(self.sids('ferns', agent='codex'), [SID_X])
        self.assertEqual(self.sids('ferns', agent='claude'), [SID_1])
        self.assertEqual(self.sids('ferns', folder='proj'), [SID_X])
        self.assertEqual(self.sids('ferns', to=NOW - 4000), [SID_1])
        self.assertEqual(self.sids('ferns', **{'from': NOW - 4000}), [SID_X])
        self.assertEqual(self.sids('ferns', skip=[SID_X]), [SID_1])
        self.assertEqual(self.sids('"ferns watered"'), [SID_X])
        self.assertEqual(self.sids('"watered ferns"'), [])
        one = self.find('ferns', limit=1)
        self.assertEqual((one['total'], one['more'], one['chats'][0]['count']), (2, True, 2))
        for h in one['chats'][0]['hits']:
            r = self.rpc('transcript', SID_X, at=h['o'])
            self.assertIn(''.join(t for t, _ in h['parts']),
                          [x.get('text') for x in r['items'] if x.get('o') == h['o']])
        self.assertEqual(self.sids('ferns', before=one['chats'][0]['last']), [SID_1])
        for bad in ({'agent': 'x'}, {'limit': 'x'}, {'from': 'x'}, {'folder': 1}):
            self.find('ferns', ok=False, **bad)
        for q in ('', '  ', '***', '_'):
            self.find(q, ok=False)
        for q in ('NEAR(', 'a OR', '-x', 'text:ferns', "don't", '"open', 'c++'):
            self.find(q)

    def test_only_what_is_new_is_read_and_what_is_gone_goes(self):
        p = self.chat(SID_1, [said('user', 'alpha')])
        half = json.dumps(said('assistant', 'gamma', 9)).encode()
        self.chat(SID_2, [said('user', 'alpha too')])
        self.assertEqual(set(self.sids('alpha')), {SID_1, SID_2})
        self.chat(SID_1, [said('assistant', 'beta', 5)], at=NOW - 50, mode='ab')
        with open(p, 'ab') as f:
            f.write(half)  # still being written
        self.assertEqual((self.sids('beta'), self.sids('gamma')), ([SID_1], []))
        with open(p, 'ab') as f:
            f.write(b'\n')
        c = self.find('gamma')['chats'][0]
        self.assertEqual(p.read_bytes()[c['hits'][0]['o']:].split(b'\n')[0], half)
        self.assertEqual(self.find('alpha')['chats'][0]['count'], 1, 'not read twice')
        self.chat(SID_1, [said('user', 'written anew, longer than it was before')], at=NOW - 40)
        self.assertEqual((self.sids('alpha'), self.sids('anew'), len(self.spawned)), ([SID_2], [], 2), 'its old text goes first')
        self.sb.run_search_index()
        self.assertEqual((self.sids('alpha'), self.sids('anew')), ([SID_2], [SID_1]))
        p.unlink()
        self.assertEqual(self.sids('anew'), [])
        self.sb.run_search_index()
        import sqlite3
        db = sqlite3.connect(str(self.sb.search_dir() / 'said.db'))
        self.assertEqual(db.execute('SELECT count(*) FROM said').fetchone()[0], 1)
        db.execute("INSERT INTO fts(fts, rank) VALUES('integrity-check', 1)")
        db.close()

    def test_private_limited_and_removable(self):
        self.chat(SID_1, [said('user', 'old secret ' + 'a' * 500)], at=NOW - 900)
        self.chat(SID_2, [said('user', 'new secret ' + 'b' * 500)], at=NOW - 60)
        self.assertEqual(len(self.sids('secret')), 2)
        d = self.sb.search_dir()
        if os.name != 'nt':
            self.assertEqual(stat.S_IMODE(d.stat().st_mode), 0o700)
            self.assertEqual({stat.S_IMODE(f.stat().st_mode) for f in d.iterdir()}, {0o600})
        r = self.sb.rpc({'verb': 'search_index'}, NOW, agents=[])
        self.assertEqual((r['on'], r['chats'], r['messages'], r['max']), (True, 2, 2, 512 << 20))
        self.assertGreater(r['size'], 0)
        r = self.sb.rpc({'verb': 'search_index', 'on': False}, NOW, agents=[])
        self.assertEqual((r['on'], r['made'], d.exists()), (False, False, False))
        r = self.find('secret')
        self.assertEqual((r['off'], r['chats'], d.exists()), (True, [], False), 'a search does not make it again')
        self.assertTrue(self.sb.rpc({'verb': 'search_index', 'on': True}, NOW, agents=[])['on'])
        self.assertEqual(set(self.sids('secret')), {SID_2, SID_1})

    def left(self, *words):
        """Which of these are still somewhere in the index's files."""
        raw = b''.join(f.read_bytes() for f in self.sb.search_dir().iterdir())
        return [w for w in words if w.encode() in raw]

    def sound(self):
        db = self.sb.search_open()
        db.execute("INSERT INTO fts(fts, rank) VALUES('integrity-check', 1)")
        self.assertEqual(db.execute('PRAGMA integrity_check').fetchone()[0], 'ok')
        db.close()

    def many(self, rnd, sids, rounds=4, each=5):
        """Chats that all grow a little between two passes, as they do: their messages end up side by side in the file."""
        for r in range(rounds):
            for i, sid in enumerate(sids):
                rows = [said('user', f'mark{i:03d}z ' + ' '.join(f'w{rnd.randrange(9000)}' for _ in range(rnd.choice((3, 9, 60)))), r * 10 + k)
                        for k in range(each)]
                self.chat(sid, rows, at=NOW - 900 + r * 100 + i, mode='ab')
            self.sb.run_search_index()

    def test_a_deleted_chat_leaves_no_word_in_the_file(self):
        rnd = random.Random(7)
        sids = [f'{i:08x}-1111-4222-8333-444444444444' for i in range(60)]
        self.many(rnd, sids)
        gone = rnd.sample(range(60), 30)
        for i in gone:
            (self.cdir / 'projects' / 'p1' / f'{sids[i]}.jsonl').unlink()
        self.sb.run_search_index()
        self.assertEqual(self.left(*(f'mark{i:03d}z' for i in gone), *(sids[i] for i in gone)), [])
        self.assertEqual({sids.index(s) for i in range(60) if i not in gone for s in self.sids(f'mark{i:03d}z')}, set(range(60)) - set(gone))
        self.sound()

    def test_the_only_chat_deleted_is_gone_at_once_and_from_the_file(self):
        p = self.chat(SID_1, [said('user', 'Marigold plans'), said('assistant', 'Zinnia too', 1)])
        self.assertEqual(self.sids('zinnia'), [SID_1])
        p.unlink()
        self.assertEqual((self.sids('zinnia'), len(self.spawned)), ([], 1))
        self.sb.run_search_index()
        self.assertEqual(self.left('Marigold', 'marigold', 'Zinnia', 'zinnia', SID_1), [])
        self.sids('zinnia')
        self.assertEqual(len(self.spawned), 1, 'nothing is left to do')

    def test_a_deleted_chat_is_not_found_while_a_pass_runs(self):
        p = self.chat(SID_1, [said('user', 'marigold')])
        self.chat(SID_2, [said('user', 'marigold')], at=NOW - 90)
        self.assertEqual(len(self.sids('marigold')), 2)
        (self.sb.search_dir() / 'pass.lock').write_text(json.dumps({'pid': os.getpid(), 'ts': self.sb.time.time()}))
        p.unlink()
        r = self.find('marigold')
        self.assertEqual(([c['sid'] for c in r['chats']], r['total'], r['partial']), ([SID_2], 1, True))

    def test_a_running_pass_takes_out_what_is_deleted_meanwhile(self):
        ps = [self.chat(s, [said('user', f'marigold {s}')], at=NOW - i) for i, s in enumerate((SID_1, SID_2))]
        db, read = self.sb.search_open(), self.sb.SearchPass.read

        def slow(run, path, *a):
            if path == str(ps[1]):
                ps[0].unlink()
            return read(run, path, *a)
        self.sb.SearchPass.read = slow
        self.sb.search_pass(db, 30)
        db.close()
        self.assertEqual((self.left(SID_1), self.left(SID_2)), ([], [SID_2]))

    def test_a_deleted_chat_goes_without_a_search(self):
        p = self.chat(SID_1, [said('user', 'marigold')])
        self.chat(SID_2, [said('user', 'zinnia')])
        self.sb.spawn_account_refresh = lambda *a, **k: None
        ask = lambda now: self.assertTrue(self.sb.rpc({'verb': 'list'}, now, agents=[])['ok'])
        ask(NOW)
        self.assertFalse(self.sb.search_dir().exists(), 'nothing is made before the first search')
        self.sids('marigold')
        ask(NOW)
        self.assertEqual(self.spawned, [])
        p.unlink()
        self.chat(SID_1.replace('1', '3'), [said('user', 'not asked for yet')])
        ask(NOW + 10)
        self.assertEqual(self.spawned, [], 'not at every look')
        ask(NOW + 60)
        self.assertEqual(self.spawned, [('tidy',)])
        self.sb.run_search_index(True)
        self.assertEqual(self.left('marigold', 'asked'), [], 'and nothing new is read for it')
        ask(NOW + 120)
        self.assertEqual(len(self.spawned), 1)

    def test_the_file_stays_under_its_limit(self):
        rnd, limit, most = random.Random(3), 4 << 20, [0]
        self.sb.SEARCH_FILE_MAX = limit
        alive = self.sb.SearchPass.alive

        def watch(run):
            most[0] = max(most[0], sum(f.stat().st_size for f in self.sb.search_dir().glob('said.db*')))
            alive(run)
        self.sb.SearchPass.alive = watch
        sids = [f'{i:08x}-1111-4222-8333-444444444444' for i in range(60)]
        for r in range(6):  # 2 MB of new text each time
            for i in range(r * 10, r * 10 + 10):
                self.chat(sids[i], [said('user', f'common mark{i:03d}z ' + ' '.join(f'w{rnd.randrange(30000)}' for _ in range(300)), k)
                                    for k in range(100)], at=NOW - 6000 + i)
            self.sb.run_search_index()
        self.assertLess(most[0], limit)
        r = self.find('common', limit=100)
        got = [sids.index(c['sid']) for c in r['chats']]
        self.assertEqual(max(got), 59)
        self.assertGreater(len(got), 5)
        self.assertEqual((r['partial'], r['cut']), (False, NOW - 6000 + min(got) - 1 if r['chats'][-1]['count'] == 100 else r['cut']))
        self.assertEqual(self.left(*(f'mark{i:03d}z' for i in range(min(got) - 1))), [], 'and what went is out of the file')
        self.sound()
        run = []
        self.sb.SearchPass.read = lambda *a: run.append(a)
        self.sb.run_search_index()
        self.assertEqual(run, [], 'what did not fit is not read again and again')

    def test_a_cleanup_that_was_stopped_goes_on(self):
        rnd = random.Random(5)
        sids = [f'{i:08x}-1111-4222-8333-444444444444' for i in range(12)]
        self.sb.SEARCH_FILE_MAX = 4 << 20
        self.many(rnd, sids, each=40)
        (self.cdir / 'projects' / 'p1' / f'{sids[4]}.jsonl').unlink()
        flush, stops = self.sb.SearchPass.flush, 0
        for after in range(1, 60):
            def stop(run, n=[0]):
                n[0] += 1
                if n[0] > after:
                    raise TimeoutError('the search index is in use')
                flush(run)
            self.sb.SearchPass.flush = stop
            self.sb.run_search_index()
            self.sb.SearchPass.flush = flush
            stops += (self.sb.search_dir() / 'clean').exists()
            got = [self.find(f'mark{i:03d}z') for i in range(12)]
            found = {c['sid'] for r in got for c in r['chats']}
            self.assertLessEqual(found, set(sids) - {sids[4]}, after)
            if not got[0]['partial']:
                self.assertEqual(found, set(sids) - {sids[4]}, after)
            if not (self.sb.search_dir() / 'clean').exists():
                break
        self.assertGreater(stops, 1)
        self.sb.run_search_index()
        self.assertEqual(self.left('mark004z', sids[4]), [])
        self.sound()

    def test_a_cleanup_that_was_stopped_starts_from_a_new_full_text_table(self):
        """What the merging of a stopped one can end with: words of a chat that is gone, in a table of one part."""
        self.chat(SID_1, [said('user', 'marigold')])
        self.find('marigold')
        db = self.sb.search_open()
        db.execute("INSERT INTO fts(rowid, text) VALUES(?, 'leftoverword')", (1 << 50,))
        db.execute("INSERT INTO fts(fts) VALUES('optimize')")
        db.close()
        (self.sb.search_dir() / 'clean').touch()
        self.assertNotEqual(self.left('leftoverword', SID_2), [])
        self.sb.run_search_index(True)
        self.assertEqual(self.left('leftoverword', SID_2), [])
        self.assertFalse((self.sb.search_dir() / 'clean').exists())
        self.assertEqual(self.sids('marigold'), [SID_1])
        self.sound()

    @unittest.skipUnless(hasattr(signal, 'SIGKILL'), 'needs SIGKILL')
    def test_a_cleanup_killed_at_any_step_is_finished_by_the_next(self):
        rnd = random.Random(8)
        sids = [f'{i:08x}-1111-4222-8333-444444444444' for i in range(8)]
        self.many(rnd, sids, each=12)
        gone = sids[2:5]
        for x in gone:
            (self.cdir / 'projects' / 'p1' / f'{x}.jsonl').unlink()
        d, keep, steps = self.sb.search_dir(), self.tmp / 'keep', self.tmp / 'steps'
        shutil.copytree(d, keep)

        def tidy(at):
            """One pass in a process of its own, killed just before its at-th statement."""
            child = search_child(self.tmp, """
steps, at = Path(sys.argv[2]), int(sys.argv[3])
class DB:
    def __init__(s, db):
        s.db, s.n = db, 0

    def __getattr__(s, k):
        return getattr(s.db, k)

    def execute(s, *a):
        s.n += 1
        steps.write_text(str(s.n))
        if s.n == at:
            os.kill(os.getpid(), signal.SIGKILL)
        return s.db.execute(*a)
init = sb.SearchPass.__init__
sb.SearchPass.__init__ = lambda run, db, *a, **k: init(run, DB(db), *a, **k)
sb.run_search_index(True)
""", steps, at or 0)
            try:
                return child.wait(timeout=60)
            finally:
                if child.poll() is None:
                    child.kill()
                    child.wait()
        self.assertEqual(tidy(None), 0)
        n, marked = int(steps.read_text()) - 8, 0  # (a little fewer another time: some are done by the clock)
        self.assertGreater(n, 40)
        for at in sorted({1 + i * (n - 1) // 24 for i in range(25)}):
            with self.subTest(at=at):
                shutil.rmtree(d)
                shutil.copytree(keep, d)
                self.assertEqual(tidy(at), -signal.SIGKILL)
                marked += (d / 'clean').exists()
                left = [x for i, x in enumerate(sids) if x in gone and self.left(f'mark{i:03d}z', x)]
                self.assertTrue((d / 'clean').exists() or not left or len(left) == len(gone), 'begun, and nothing says so')
                self.assertEqual(tidy(None), 0)
                self.assertFalse((d / 'clean').exists())
                self.assertEqual([x for i, x in enumerate(sids) if x in gone and self.left(f'mark{i:03d}z', x)], [])
                self.sound()
        self.assertGreater(marked, 10)

    def test_the_users_own_codex_chats_go_with_their_setting(self):
        self.write([meta(SID_X, self.cwd), ev('user_message', 1, message='Marigold plans')], home=self.home / '.codex')
        self.chat(SID_1, [said('user', 'marigold')])
        self.assertEqual(self.sids('marigold'), [SID_1])
        sb_options(self.sb, setup_own_codex=True)
        self.assertEqual(set(self.sids('marigold')), {SID_1, SID_X})
        sb_options(self.sb)
        self.assertIn(('tidy',), self.spawned)
        self.assertEqual(self.sids('marigold'), [SID_1])
        self.sb.run_search_index(True)
        self.assertEqual(self.left('Marigold', SID_X), [])

    def test_of_the_own_codex_only_what_switchboard_ran_is_found(self):
        own = self.home / '.codex'
        own.mkdir()
        (own / 'signed-in-marker').write_text('')
        self.sb.codex_default_look(NOW)
        self.write([meta(SID_X, self.cwd), ev('user_message', 1, message='Marigold plans')], home=own)
        self.write([meta(SID_Y, self.cwd), ev('user_message', 1, message='Marigold too')], SID_Y, home=own)
        (self.sb.codex_state() / 'runs' / f'{1:020x}.json').write_text(json.dumps(
            {'run': f'{1:020x}', 'sid': SID_X, 'account': 'codex-default', 'cwd': self.cwd, 'created': NOW, 'status': 'stopped'}))
        self.assertEqual(self.sids('marigold'), [SID_X])

    def test_an_account_removed_with_its_folder_goes_right_away(self):
        self.write([meta(SID_X, self.cwd), ev('user_message', 1, message='Marigold plans')])
        self.assertEqual(self.sids('marigold'), [SID_X])
        self.assertEqual(self.sb.codex_runs(), [])
        self.assertTrue(self.sb.account_remove({'account': 'personal', 'delete': True}, NOW)['deleted'])
        self.assertEqual((self.spawned[:1], self.sids('marigold')), ([('tidy',)], []))
        self.sb.run_search_index(True)
        self.assertEqual(self.left('Marigold', SID_X), [])

    def test_a_folder_that_cannot_be_read_now_keeps_its_chats(self):
        self.chat(SID_1, [said('user', 'marigold')])
        self.sids('marigold')
        d, scan = str(self.cdir / 'projects' / 'p1'), os.scandir

        def no(p='.'):
            if str(p) == d:
                raise PermissionError(13, 'no')
            return scan(p)
        self.sb.os.scandir = no
        try:
            self.sb.run_search_index()
        finally:
            self.sb.os.scandir = scan
        self.assertEqual(self.left('marigold'), ['marigold'])

    def test_reading_goes_on_where_it_stopped(self):
        self.chat(SID_1, [said('user', f'word{i} common', i) for i in range(50)], at=NOW - 60)
        self.chat(SID_2, [said('user', 'common')], at=NOW - 900)
        self.sb.SEARCH_INLINE = 0
        r = self.find('common')
        self.assertEqual((r['partial'], r['left'], r['files'], len(self.spawned)), (True, 2, 2, 1))
        lock = self.sb.search_dir() / 'pass.lock'
        lock.write_text(json.dumps({'pid': os.getpid(), 'ts': self.sb.time.time()}))
        self.assertTrue(self.find('common')['partial'], 'another process is at it')
        lock.unlink()
        free, self.sb.SEARCH_FREE = self.sb.SEARCH_FREE, 1 << 62
        r = self.find('common')
        self.assertEqual((r['full'], r['partial'], len(self.spawned)), (True, False, 1), 'no room: it does not go on trying')
        self.sb.SEARCH_FREE = free
        for _ in range(60):  # each pass has no time at all: it still gets one line further
            db = self.sb.search_open()
            run = self.sb.SearchPass(db, 0)
            run.over = lambda run=run, n=[0]: n.__setitem__(0, n[0] + 1) or n[0] > 1
            run.run()
            db.close()
        self.sb.run_search_index()
        self.sb.SEARCH_INLINE = 30
        self.assertEqual([c['count'] for c in self.find('common')['chats']], [50, 1])

    def test_a_damaged_index_is_made_again(self):
        self.chat(SID_1, [said('user', 'alpha')])
        self.sids('alpha')
        for f in self.sb.search_dir().iterdir():
            f.write_bytes(b'not a database, ' * 500)
        self.assertEqual(self.sids('alpha'), [SID_1])

    def test_a_damaged_index_goes_without_a_search(self):
        """It may hold the words of deleted chats, and no pass can take them out of it any more."""
        for how in ('the messages', 'the whole file'):
            with self.subTest(how):
                p = self.chat(SID_1, [said('user', 'Marigold ' + 'a' * 3000, k) for k in range(40)])
                self.chat(SID_2, [said('user', 'Zinnia ' + 'b' * 3000, k) for k in range(40)])
                self.sids('marigold')
                f, db = self.sb.search_dir() / 'said.db', self.sb.search_open()
                db.execute('PRAGMA wal_checkpoint(TRUNCATE)')
                page = db.execute("SELECT rootpage FROM sqlite_master WHERE name='said0'").fetchone()[0]
                db.close()
                raw = bytearray(f.read_bytes())
                at = (page - 1) * 4096
                raw[at:at + 4096 if how == 'the messages' else len(raw)] = b'\xaa' * (4096 if how == 'the messages' else len(raw) - at)
                f.write_bytes(raw)
                p.unlink()
                self.spawned.clear()
                self.sb.search_tend(NOW + 100)
                if self.spawned:
                    self.sb.run_search_index(*self.spawned[0])
                self.assertEqual(self.left('Marigold') if self.sb.search_dir().exists() else [], [])
                self.assertEqual((self.sids('zinnia'), self.sids('marigold')), ([SID_2], []))
                (self.sb.search_dir() / 'seen').unlink(missing_ok=True)

    def test_chats_with_the_same_time_are_all_on_some_page(self):
        sids = [f'{i:08x}-1111-4222-8333-444444444444' for i in range(5)]
        for s in sids:
            self.chat(s, [said('user', 'marigold')])
        got, kw = [], {}
        for _ in range(5):
            r = self.find('marigold', limit=2, **kw)
            self.assertEqual(r['total'], 5)
            got += [c['sid'] for c in r['chats']]
            if not r['more']:
                break
            kw = {'before': r['chats'][-1]['last'], 'after': r['chats'][-1]['sid']}
        self.assertEqual(got, sids)
        self.assertEqual(self.sids('marigold', before=kw['before'], after=sids[3], same=True), sids[3:])

    def test_several_first_searches_at_once(self):
        self.chat(SID_1, [said('user', 'marigold')])
        for turn in range(12):
            self.sb.search_remove()
            go, ready, kids = self.tmp / f'go{turn}', self.tmp / f'ready{turn}', []
            ready.mkdir()
            try:
                for n in range(6):
                    kids.append(search_child(self.tmp, """
Path(sys.argv[2]).touch()
go = Path(sys.argv[3])
deadline = time.monotonic() + 90
while not go.exists():
    if time.monotonic() >= deadline:
        raise TimeoutError('start barrier')
    time.sleep(0.002)
result = sb.rpc({'verb': 'search', 'q': 'marigold'}, float(sys.argv[4]), agents=[])
if not result['ok']:
    raise RuntimeError(result)
""", ready / str(n), go, NOW))
                deadline = time.monotonic() + 60
                while len(list(ready.iterdir())) < 6:
                    if time.monotonic() >= deadline or any(k.poll() is not None for k in kids):
                        self.fail('A search child failed to reach the start barrier')
                    time.sleep(0.005)
                go.touch()
                self.assertEqual([k.wait(timeout=60) for k in kids], [0] * 6, turn)
            finally:
                for k in kids:
                    if k.poll() is None:
                        k.kill()
                    k.wait()
            self.assertEqual(self.sids('marigold'), [SID_1])
        self.sound()

    def test_existing_index_remains_searchable_without_writing_during_backoff(self):
        self.chat(SID_1, [said('user', 'marigold')])
        self.assertEqual(self.sids('marigold'), [SID_1])
        with mock.patch.object(self.sb, '_search_disk_tight', return_value=True), mock.patch.object(self.sb, 'search_pass') as run:
            self.sb._search_full_note(NOW)
            r = self.find('marigold')
            run.assert_not_called()
            self.assertEqual((r['chats'][0]['sid'], r['full'], r['partial']), (SID_1, True, False))

    def test_full_disk_search_backs_off_and_reports_waiting_for_space(self):
        with mock.patch.object(self.sb, '_search_disk_tight', return_value=True):
            w1 = self.sb._search_full_note(1000.0)
            self.assertEqual(w1, 60)
            self.assertTrue(self.sb._search_full_waiting(1030.0))
            self.assertFalse(self.sb._search_full_waiting(1061.0))
            w2 = self.sb._search_full_note(1061.0)
            self.assertEqual(w2, 120)
            self.assertTrue(self.sb._search_full_waiting(1150.0))
            r = self.sb.rpc_search({'q': 'marigold'}, 1100.0)
            self.assertEqual((r['ok'], r['full'], r['partial'], r['chats']), (True, True, False, []))
            self.assertEqual(self.spawned, [])
        with mock.patch.object(self.sb, '_search_disk_tight', return_value=False):
            self.assertFalse(self.sb._search_full_waiting(1100.0))


class ServerSearch(v.ServerBase):
    def setUp(self):
        super().setUp()
        self.found, base = {'desk': [], 'tower': []}, self.f.__call__
        self.extra = {}

        def call(target, req, timeout):
            name = 'desk' if target == 'me@x' else 'tower'
            if req['verb'] == 'search':
                self.f.calls.append((name, req))
                if self.found[name] is None:
                    raise OSError('gone')
                at, sid = req.get('before', 9e12), req.get('after', '~')
                cs = [c for c in sorted(self.found[name], key=lambda c: (-c['last'], c['sid'])) if c['sid'] not in req['skip'] and (
                    c['last'] < at or (c['last'] == at and (c['sid'] > sid or (c['sid'] == sid and req.get('same')))))]
                return dict({'ok': True, 'chats': cs[:req['limit']], 'total': len(cs), 'more': len(cs) > req['limit']}, **self.extra)
            if req['verb'] == 'search_index':
                self.f.calls.append((name, req))
                return {'ok': True, 'on': req.get('on', True), 'made': True, 'size': 5, 'max': 9, 'chats': 1, 'messages': 2}
            return base(target, req, timeout)
        self.app.fleet.transport = call
        self.f.features = {n: ['browse', 'search', 'transcript'] for n in ('desk', 'tower')}
        self.app.fleet.poll()

    def hit(self, n, age):
        return {'sid': v.sid(n), 'agent': 'claude', 'title': f't{n}', 'last': NOW - age, 'count': 1, 'hits': []}

    def get(self, **q):
        return self.app.get('/api/search', {k: [str(x)] for k, x in q.items()})

    def test_each_acp_filter_reaches_the_computer(self):
        for agent in ('antigravity', 'opencode', 'copilot'):
            self.get(q='menu', machine='desk', agent=agent)
            asked = [r for _, r in self.f.calls if r['verb'] == 'search']   # other checks may ask in between
            self.assertEqual(asked[-1]['agent'], agent)

    def test_old_helper_rejecting_an_acp_filter_is_not_an_empty_result(self):
        with mock.patch.object(self.app, '_call', side_effect=server.HttpError(400, 'agent is claude or codex')):
            r = self.get(q='menu', machine='desk', agent='antigravity')
        self.assertEqual(r['missing'][0]['why'], 'old')

    def test_every_computer_in_one_list_a_page_at_a_time(self):
        self.found = {'desk': [self.hit(1, 10), self.hit(3, 30)], 'tower': [self.hit(2, 20), self.hit(4, 40)]}
        r = self.get(q='x', limit=3)
        self.assertEqual([c['sid'] for c in r['chats']], [v.sid(1), v.sid(2), v.sid(3)])
        self.assertEqual((r['total'], r['more'], r['missing'], r['reading'], r['chats'][1]['machine']), (4, True, [], [], 'tower'))
        r = self.get(q='x', limit=3, before=r['next'])
        self.assertEqual(([c['sid'] for c in r['chats']], r['more'], r['next']), ([v.sid(4)], False, None))
        r = self.get(q='x', machine='tower', agent='claude', folder='proj', **{'from': 5})
        self.assertEqual({c['machine'] for c in r['chats']}, {'tower'})
        req = self.f.calls[-1][1]
        self.assertEqual((req['agent'], req['folder'], req['from']), ('claude', 'proj', 5.0))
        for bad in ({'q': ''}, {'q': 'x', 'agent': 'y'}, {'q': 'x', 'from': 'nan'}, {'q': 'x', 'limit': 'z'}, {'q': 'x', 'machine': 'nope'}):
            with self.subTest(bad=bad), self.assertRaises(server.HttpError):
                self.get(**bad)

    def test_the_next_page_has_the_chats_with_the_same_time(self):
        self.found = {'desk': [self.hit(n, 10) for n in (1, 3, 4, 5)], 'tower': [self.hit(n, 10) for n in (1, 2, 3)]}
        for limit in (1, 2, 3):
            got, kw = [], {}
            for _ in range(9):
                r = self.get(q='x', limit=limit, **kw)
                got += [(c['sid'], c['machine']) for c in r['chats']]
                if not r['more']:
                    break
                kw = {'before': r['next']}
            self.assertEqual(got, [(v.sid(1), 'desk'), (v.sid(1), 'tower'), (v.sid(2), 'tower'), (v.sid(3), 'desk'), (v.sid(3), 'tower'),
                                   (v.sid(4), 'desk'), (v.sid(5), 'desk')], limit)
        for bad in ('x', '5,', '5,x,desk', 'nan,' + v.sid(1) + ',desk'):
            with self.subTest(bad), self.assertRaises(server.HttpError):
                self.get(q='x', before=bad)

    def test_search_dispatch_does_not_derive_chat_state_or_call_unknown_offline(self):
        self.app.fleet.state['tower']['online'] = None
        with mock.patch.object(self.app.fleet, 'snapshot', side_effect=AssertionError('extra board read')):
            result = self.app.feat.search._ask(['tower'], lambda name: {})
        self.assertEqual(result['tower'][0], 'error')

    def test_unknown_search_support_is_not_an_old_helper(self):
        for features in (None, 1, 'search'):
            self.app.fleet.state['tower'].update(online=True, features=features)
            self.assertEqual(self.app.feat.search._ask(['tower'], lambda name: {})['tower'][0], 'error')

    def test_a_computer_that_did_not_answer_is_named(self):
        self.found = {'desk': [self.hit(1, 10)], 'tower': None}
        r = self.get(q='x')
        self.assertEqual(([c['sid'] for c in r['chats']], [(m['machine'], m['why']) for m in r['missing']]), ([v.sid(1)], [('tower', 'error')]))
        self.app.fleet.state['tower'].update(online=True, features=[])
        self.assertEqual(self.get(q='x')['missing'][0]['why'], 'old')
        self.app.fleet.state['tower']['online'] = False
        m = self.get(q='x')['missing'][0]
        self.assertEqual((m['why'], m['text']), ('offline', f"{m['label']} is offline. Reconnect it and search again."))
        self.extra = {'partial': True, 'left': 7, 'files': 9}
        self.assertEqual([(m['machine'], m['left']) for m in self.get(q='x')['reading']], [('desk', 7)])
        self.extra = {'off': True}
        self.assertEqual(self.get(q='x', machine='desk')['missing'][0]['why'], 'off')

    def test_chats_claude_started_stay_out_and_nothing_is_kept_here(self):
        self.found['desk'] = [dict(self.hit(1, 10), hits=[{'o': 0, 'parts': [['marigold', True]]}]), self.hit(2, 20)]
        self.f.rows['desk'] = [{'sid': v.sid(n), 'title': f'Named {n}', 'mtime': NOW - n, 'last': NOW - n} for n in (1, 2)]
        self.app.feat.browse.refresh('desk', force=True)
        self.app.feat.search.started = type('S', (), {'hider': lambda s: lambda k, r=None: k.endswith(v.sid(2))})()
        r = self.get(q='marigold')
        self.assertEqual([(c['sid'], c['title']) for c in r['chats']], [(v.sid(1), 'Named 1')])
        self.assertIn([v.sid(2)], [q['skip'] for n, q in self.f.calls if q['verb'] == 'search'])
        self.assertFalse([f for f in self.state.rglob('*') if f.is_file() and b'marigold' in f.read_bytes()])

    def test_the_index_can_be_seen_and_deleted(self):
        r = self.app.get('/api/search/index', {})
        self.assertEqual([(m['machine'], m['size'], m['max'], m['on']) for m in r['machines']], [('desk', 5, 9, True), ('tower', 5, 9, True)])
        before = len(self.f.calls)
        self.assertFalse(self.app.post('/api/search/index', {'machine': 'desk', 'on': False})['machines'][0]['on'])
        # (the server looks for new chats meanwhile, so other requests may come between) Nothing turns it on again.
        self.assertEqual([c for c in self.f.calls[before:] if c[1]['verb'] == 'search_index'], [('desk', {'verb': 'search_index', 'on': False})])
        for bad in ({}, {'on': 1, 'machine': 'desk'}, {'on': True}, {'on': True, 'machine': 'nope'}):
            with self.subTest(bad=bad), self.assertRaises(server.HttpError):
                self.app.post('/api/search/index', bad)

    def test_one_result_page_can_cross_more_than_seven_hidden_chats(self):
        self.found['desk'] = [self.hit(i, i) for i in range(1, 10)]
        self.found['tower'] = [self.hit(10, 30)]
        hidden = {v.sid(i) for i in range(1, 9)}
        self.app.feat.search.started = type('S', (), {
            'hider': lambda s: lambda k, r=None: k.split('/')[-1] in hidden
        })()
        first = self.get(q='x', limit=1)
        self.assertEqual(first['chats'][0]['sid'], v.sid(9))
        self.assertEqual(self.get(q='x', limit=1, before=first['next'])['chats'][0]['sid'], v.sid(10))

    def test_unlisted_hidden_chats_on_one_computer_do_not_cut_other_results_short(self):
        # Desk has 2 hidden chats (newer: 10s and 20s ago) plus 1 visible chat (50s ago); tower has 1 visible chat (90s ago).
        # Asking with limit=2 must re-ask desk with the hidden chats skipped so desk's visible chat at 50s ago is returned before tower's.
        self.found['desk'] = [self.hit(1, 10), self.hit(2, 20), self.hit(3, 50)]
        self.found['tower'] = [self.hit(4, 90)]
        self.app.feat.search.started = type('S', (), {
            'hider': lambda s: lambda k, r=None: k.endswith(v.sid(1)) or k.endswith(v.sid(2))
        })()
        r = self.get(q='x', limit='2')
        self.assertEqual([(c['sid'], c['machine']) for c in r['chats']], [(v.sid(3), 'desk'), (v.sid(4), 'tower')])
        self.assertEqual(r['total'], 2)
        self.assertFalse(r['more'])

    def test_codex_keep_and_started_move_from_stand_in_id_to_real_id(self):
        run = 'a1b2c3d4e5f6a7b8c9d0'
        stand_in = f'{run[:8]}-{run[8:12]}-{run[12:16]}-{run[16:20]}-000000000000'
        real_sid = v.sid(99)
        self.app.feat.reaper.set_keep('desk', stand_in, True)
        self.app.feat.started.mark(f'desk/{stand_in}', 'claude')
        snap = {'machines': [{'name': 'desk', 'sessions': [
            {'sid': real_sid, 'bg_id': run, 'agent': 'codex', 'title': 'Codex chat'},
        ]}]}
        self.app.feat.reaper.migrate_codex(snap['machines'])
        self.app.feat.started.apply(snap, show=True)
        keep = self.app.feat.reaper.keep()
        self.assertIn(f'desk/{real_sid}', keep)
        self.assertNotIn(f'desk/{stand_in}', keep)
        self.assertEqual(snap['machines'][0]['sessions'][0]['started_by'], 'claude')
        self.assertNotIn(f'desk/{stand_in}', self.app.feat.started.d)

    def test_reconnect_search_and_open_on_returning_host(self):
        self.found = {'desk': [self.hit(1, 10)], 'tower': [self.hit(2, 20)]}
        self.app.fleet.state['tower']['online'] = False
        start = time.monotonic()
        partial = self.get(q='sample')
        self.assertLess(time.monotonic() - start, 1)
        self.assertEqual([c['sid'] for c in partial['chats']], [v.sid(1)])
        self.assertEqual(partial['missing'][0]['why'], 'offline')
        self.app.fleet.poll()
        result = self.get(q='sample')
        self.assertFalse(result['missing'])
        self.assertEqual([c['sid'] for c in result['chats']], [v.sid(1), v.sid(2)])
        target = result['chats'][1]
        self.app.get('/api/transcript/{machine}/{sid}'.format(**target), {'at': ['120']})
        self.assertEqual(self.f.calls[-1], ('tower', {'verb': 'transcript', 'sid': v.sid(2), 'at': 120}))

    def test_a_result_opens_at_its_message(self):
        self.app.get(f'/api/transcript/desk/{v.sid(1)}', {'at': ['120']})
        self.assertEqual(self.f.calls[-1], ('desk', {'verb': 'transcript', 'sid': v.sid(1), 'at': 120}))
        self.app.fleet.state['desk']['features'] = ['transcript']
        with self.assertRaises(server.HttpError):
            self.app.get(f'/api/transcript/desk/{v.sid(1)}', {'at': ['120']})


if __name__ == '__main__':
    unittest.main()
