"""The person's settings for chats that chats start: how many work at a time (#914), and Antigravity without asking (#925)."""
import io, json, tempfile, time, unittest
from contextlib import redirect_stdout
from pathlib import Path
from unittest import mock
from tests.helpers import fresh_sb, until
from tests import test_agy_mode as agy_mode  # (its tests stay there)
from tests.test_agy_model import ModelBase
from tests.test_sent_limits import OTHER, THIRD, Base as LineBase
from tests.test_sub_chats import APP, FEATURES, FROM, Base, chat  # (which puts server/ on the path)
import later, server, subchats  # noqa: E402

SHIPPED = subchats.limits(None)  # read before Base makes them small
DEFAULTS = {'chat': 5, 'computer': 5, 'all': 12, 'line': 20, 'lines': 80}
PHONES = ('SwitchboardApp/2', 'SwitchboardAndroid/2')


class Set(LineBase):
    def limit(self, **kw):
        return self.app.post('/api/prefs', {'sub_limits': kw}, APP)['sub_limits']

    def own(self, n, machine='desk'):
        rows = self.app.post('/api/machines', {'op': 'sub_max', 'machine': machine, 'sub_max': n}, APP)['machines']
        return next(m['sub_max'] for m in rows if m['name'] == machine)

    def refused(self, code, path, body, ua=APP):
        with self.assertRaises(server.HttpError) as e:
            self.app.post(path, body, ua)
        self.assertEqual(e.exception.code, code, body)
        return str(e.exception)

    def test_todays_numbers_until_someone_sets_others_and_they_are_kept(self):
        self.assertEqual(self.app.get('/api/prefs')['sub_limits'], DEFAULTS)
        self.assertEqual(self.app.sessions()['prefs']['sub_limits'], DEFAULTS)
        self.assertEqual(self.limit(all=0), dict(DEFAULTS, all=0))
        self.assertEqual(self.limit(chat=1000), dict(DEFAULTS, all=0, chat=1000), 'the others stay')
        self.assertEqual(self.app.sessions()['prefs']['sub_limits']['chat'], 1000)
        self.assertEqual(self.own(0), 0)
        self.assertIsNone(self.own(None))

    def test_wrong_values_change_nothing(self):
        for bad in ({}, [], 5, None, {'chat': '5'}, {'chat': True}, {'chat': -1}, {'chat': 1001}, {'chat': 2.5}, {'chat': None}, {'chats': 5}, {'all': 9, 'x': 1}):
            self.refused(400, '/api/prefs', {'sub_limits': bad})
        for bad in ('5', True, -1, 1001, 2.5, []):
            self.refused(400, '/api/machines', {'op': 'sub_max', 'machine': 'desk', 'sub_max': bad})
        self.refused(400, '/api/machines', {'op': 'sub_max', 'machine': 'desk'})
        self.assertEqual(self.app.get('/api/prefs')['sub_limits'], DEFAULTS)
        self.assertNotIn('sub_max', self.app.fleet.machines['desk'])
        self.assertEqual(subchats.limits({'chat': 'x', 'all': 0, 'line': True}), dict(DEFAULTS, all=0), 'a damaged file')

    def test_only_the_person_changes_them(self):
        for ua in ('', 'Python-urllib/3.12', 'curl/8', 'Mozilla/5.0'):
            self.refused(403, '/api/prefs', {'sub_limits': {'chat': 9}}, ua)
            self.refused(403, '/api/machines', {'op': 'sub_max', 'machine': 'desk', 'sub_max': 9}, ua)
        self.assertEqual(self.app.get('/api/prefs')['sub_limits'], DEFAULTS)

    def test_an_app_header_does_not_turn_a_chat_into_a_person(self):
        for tag in ({'by': 'chat'}, {'from': {'machine': 'desk', 'sid': FROM}}):
            self.refused(403, '/api/prefs', dict(tag, sub_limits={'chat': 0}))
            self.refused(403, '/api/machines', dict(tag, op='sub_max', machine='desk', sub_max=0))
        self.assertEqual(self.app.sub_limits(), DEFAULTS)

    def test_unlimited_places_never_lift_a_hard_stop(self):
        self.limit(chat=0, computer=0, all=0)
        budget = self.app.feat.budget_for('default')
        with mock.patch.object(budget, 'status', return_value={'blocking': True, 'block': 'Hard stop.'}):
            task = self.send('Check it')
            self.app.feat.later.tick()
            self.assertEqual(self.check(task)['state'], 'queued')
            sub = {'from': {'machine': 'desk', 'sid': FROM}, 'task': 'Review.', 'name': 's'}
            self.assertIn('Hard stop.', self.refused(409, '/api/subchats', sub, ''))
            self.assertFalse(self.f.ran())
        self.turn()
        self.until(task, 'working')

    def test_claude_hard_stop_cache_never_bleeds_across_agents(self):
        self.limit(chat=0, computer=0, all=0)
        budget = self.app.feat.budget_for('default')
        now = self.app.clock()
        claude_item = {'id': 'q-111111111111', 'state': 'waiting', 'machine': 'desk', 'dispatch': 'd-111111111111',
                       'when': {'kind': 'on'}, 'plan': {'req': {'agent': 'claude', 'account': 'default'}}}
        codex_item = {'id': 'q-222222222222', 'state': 'waiting', 'machine': 'desk', 'dispatch': 'd-222222222222',
                      'when': {'kind': 'on'}, 'plan': {'req': {'agent': 'codex', 'account': None}}}
        with mock.patch.object(budget, 'status', return_value={'blocking': True, 'block': 'Hard stop.'}):
            # Claude first, then Codex: Codex must NOT inherit Claude's hard stop from places.blocks.
            places = self.app.feat.later._once()
            self.assertEqual(self.app.feat.later._waits(claude_item, now, places), 'Hard stop.')
            self.assertIsNone(self.app.feat.later._waits(codex_item, now, places))
            # Codex first, then Claude: Claude must NOT inherit Codex's None from places.blocks.
            places2 = self.app.feat.later._once()
            self.assertIsNone(self.app.feat.later._waits(codex_item, now, places2))
            self.assertEqual(self.app.feat.later._waits(claude_item, now, places2), 'Hard stop.')

    def test_a_higher_one_starts_what_waits_at_once(self):
        self.work(5, 'a')
        r = [self.send(f'l{i}', machine='tower') for i in range(3)]
        self.limit(chat=7)
        self.until(r[0], 'working')  # one at a time on a computer, as always
        self.turn()
        self.until(r[1], 'working')
        self.assertEqual(self.check(r[2])['note'],
                         'Waiting for a place: the chat that sent it has 7 chats working or waiting for an answer, the most at a time.')
        self.limit(chat=0)
        self.until(r[2], 'working')
        self.assertEqual(sorted(self.f.ran()), ['a0', 'a1', 'a2', 'a3', 'a4', 'l0', 'l1', 'l2'])  # (they start side by side)

    def test_a_lower_one_stops_nothing(self):
        a = self.work(4, 'a')
        self.limit(chat=2)
        r = self.send('l0')
        self.assertIn('has 2 chats working', r['note'])
        for _ in range(2):
            self.turn()
        self.assertEqual([self.check(x)['state'] for x in a], ['working'] * 4)
        self.assertEqual([q['verb'] for _, q in self.f.calls if q['verb'] in ('stop', 'interrupt')], [])
        self.ends(a[0]), self.ends(a[1])
        self.assertEqual(self.check(r)['state'], 'queued', 'two still work')
        self.ends(a[2])
        self.until(r, 'working')

    def test_a_computers_own_number(self):
        self.own(1)
        self.work(1, 'a')
        self.assertEqual(self.send('a1')['note'], 'Waiting for a place on Desk: 1 chat that other chats started works there, the most at a time.')
        self.until(self.send('b', machine='tower'), 'working')
        r = self.send('a2')
        self.own(0)
        self.turn()
        self.until(r, 'working')
        self.limit(computer=1, chat=0)
        self.until(self.send('a3'), 'working')  # its own goes first
        self.own(None)
        self.assertIn('Waiting for a place on Desk: 1 chat', self.send('a4')['note'])

    def test_a_sub_chat_is_held_to_all_three_and_hears_the_number(self):
        sub = {'from': {'machine': 'desk', 'sid': FROM}, 'task': 'Review.', 'name': 's'}
        self.work(2, 'a', sid=OTHER)
        for kw, words in (({'computer': 2}, '2 chats that other chats started are working on Desk'),
                          ({'computer': 5, 'all': 2}, "2 chats that other chats started are working on the user's computers")):
            self.limit(**kw)
            self.assertIn(words, self.refused(409, '/api/subchats', sub, ''))
        self.limit(all=0, chat=1)
        self.until(self.app.post('/api/subchats', sub), 'working')
        self.assertIn('1 chat of this chat is working or waits for the user', self.refused(409, '/api/subchats', dict(sub, name='t', task='Look.'), ''))

    def test_the_line_has_its_own_limits_and_the_person_always_finds_a_place(self):
        self.limit(chat=1, line=2, lines=3)
        self.work(1, 'a')
        send = lambda n, sid=FROM, at='desk': self.send(n, sid=sid, at=at)
        send('l0'), send('l1')
        body = lambda sid, at='desk': {'from': {'machine': at, 'sid': sid}, 'machine': 'desk', 'task': 'over'}
        self.assertIn('2 tasks of this chat are waiting', self.refused(409, '/api/dispatch', body(FROM), ''))
        self.work(1, 'b', sid=OTHER)
        send('m0', OTHER)
        self.assertIn('3 tasks of all chats are waiting', self.refused(409, '/api/dispatch', body(OTHER), ''))
        self.limit(line=0, lines=0)
        with mock.patch.object(later, 'MAX_WAITING', 2):
            for i in range(4):
                self.assertEqual(send(f'n{i}')['state'], 'queued')
            plan = {'machine': 'desk', 'folder': 'p', 'prompt': 'mine', 'when': {'kind': 'at', 'at': self.now[0] + 3600}}
            for _ in range(2):
                self.app.post('/api/new', plan, APP)
            self.refused(409, '/api/new', plan)  # their own have a limit still

    def test_the_computers_are_told_the_numbers(self):
        self.limit(chat=9, all=0)
        self.own(3)
        said = lambda n: self.app.fleet._list_req(self.app.fleet.machines[n])['sub_limits']
        self.assertEqual((said('desk'), said('tower')), ({'chat': 9, 'computer': 3, 'all': 0}, {'chat': 9, 'computer': 5, 'all': 0}))


class Told(unittest.TestCase):
    """What a chat reads in the tools."""
    def setUp(self):
        self.sb = fresh_sb(Path(tempfile.mkdtemp()))

    def says(self, **most):
        self.sb.remember_identity({'machine': 'desk', **({'sub_limits': most} if most else {})})
        tools = self.sb.mcp_handle({'jsonrpc': '2.0', 'id': 1, 'method': 'tools/list'})['result']['tools']
        return [t['description'] for t in tools if t['name'] in ('run_on', 'start_chat')]

    def test_the_real_numbers(self):
        self.assertEqual(SHIPPED, {'chat': 100, 'computer': 100, 'all': 100, 'line': 100, 'lines': 300})
        for text in self.says():
            self.assertTrue('At most 100 can work at a time' in text or '(100 at a time for this chat)' in text, 'an older server says nothing')
        for text in self.says(chat=9, computer=0, all=30):
            self.assertIn('9 of this chat, 30 on all computers', text)
            self.assertNotIn('5', text.partition('at a time')[2][:60])
        for text in self.says(chat=0, computer=0, all=0):
            self.assertIn('no limit on how many work at a time', text)
        self.says(chat='x', computer=1, all=1)
        self.assertEqual(self.sb.agent_conf()['sub_limits'], {'chat': 0, 'computer': 0, 'all': 0}, 'odd numbers are not taken')


class Free(Base):
    """'Sub-chats ask before they act' (sub_ask, off by default) and compatibility with saved agy_free (#925)."""
    LIFTS = (['Allowed: command(*)'], 'k1')

    def make(self, *a, known=True, **kw):
        app = super().make(*a, **kw)
        self.f.features = FEATURES + ['agy_free'] * known
        self.f.lifts, self.f.rules = self.LIFTS, ['Bash(git push:*)']
        app.fleet.poll()
        return app

    def set_ask(self, on=True, ua=APP):
        return self.app.post('/api/prefs', {'sub_ask': on}, ua)

    def put(self, on=True, ua=APP, machine='desk', **kw):
        return self.app.post('/api/machines', dict({'op': 'agy_free', 'machine': machine, 'agy_free': on, 'understood': True}, **kw), ua)

    def on(self, machine='desk'):
        return next(m['agy_free'] for m in self.app.get('/api/machines')['machines'] if m['name'] == machine)

    def test_off_until_turned_on_and_then_nothing_is_asked(self):
        """Off by default (nothing asked for any agent); turning sub_ask on makes all agents ask."""
        self.make()
        self.assertFalse(self.app.prefs()['sub_ask'])
        self.assertFalse(self.app.sessions()['prefs']['sub_ask'])
        self.f.outside = {'another-repo'}
        for kw in ({}, {'folder': 'another-repo'}):
            _, sid = self.child(agent='antigravity', name=f'n{len(kw)}', **kw)
        self.assertEqual((self.asks(), len(self.starts())), ([], 2))
        self.assertTrue(all(r.get('sub') is True and 'asks' not in r and 'lifts' not in r for r in self.starts()))
        self.assertEqual([r['agent'] for _, r in self.f.verbs('folder_check')], [])
        # turning sub_ask on restores asking
        self.set_ask(True)
        self.assertTrue(self.app.prefs()['sub_ask'])
        self.assertEqual(self.start(agent='antigravity', name='ask-agy')['state'], 'waiting')

    def test_a_yes_is_not_lost_to_a_computer_that_filled_up_meanwhile(self):
        app = self.make()
        self.set_ask(True)
        self.f.rules = []
        did = self.start(agent='antigravity')['id']
        done, sid = self.child(name='Quiet')
        self.reports(done, sid, 'Done.')
        self.until(done, 'done')
        app.post('/api/prefs', {'sub_limits': {'computer': 1, 'chat': 1}}, APP)
        self.f.rows['desk'].append(chat(OTHER))
        self.f.rows['desk'].append(chat(THIRD))
        app.fleet.poll()
        other = self.start(sid=OTHER, name='Theirs')['id']
        for _ in range(500):
            if self.check(other, OTHER)['state'] == 'working':
                break
            time.sleep(0.01)
        self.assertIn('Try again in a few minutes', self.no(409, self.start, sid=THIRD, name='New'))
        self.answer(0)
        self.until(did, 'working')

    def test_a_message_too_and_off_again_asks_again(self):
        self.make()
        did, sid = self.child(agent='antigravity')
        self.reports(did, sid, 'Done.')
        self.until(did, 'done')
        self.f.lifts = (['Allowed: mcp(*)'], 'k2')
        self.assertEqual(self.tell(did)['state'], 'working')
        until(lambda: self.f.verbs('say'))
        # The fake sees say before the job publishes its chat ID.
        until(lambda: self.app.feat.dispatch.d[did].get('sid') == sid)
        self.reports(did, sid, 'Done again.', at=200.0)
        self.until(did, 'done')
        # turning sub_ask on makes both messages and starts ask again
        self.set_ask(True)
        self.assertEqual(self.tell(did, 'Once more?')['state'], 'waiting')
        self.assertEqual(self.start(agent='antigravity', name='Two')['state'], 'waiting')

    def test_that_agent_on_that_computer_only(self):
        """sub_ask applies to all agents on all computers, not only Antigravity on one computer."""
        self.make()
        for agent, machine in (('codex', 'desk'), ('antigravity', 'tower')):
            r = self.start(agent=agent, machine=machine, name=f'free-{agent}')
            self.assertNotEqual(r.get('state'), 'waiting', (agent, machine))
        self.set_ask(True)
        self.assertEqual(self.start(agent='codex', name='ask-codex')['state'], 'waiting')
        self.assertEqual(self.start(agent='antigravity', machine='tower', name='ask-tower')['state'], 'waiting')

    def test_only_a_person_in_an_app_turns_it_on(self):
        self.make()
        for ua in ('', 'Python-urllib/3.12', 'curl/8', 'Mozilla/5.0'):
            self.assertIn('Only a person', self.no(403, self.set_ask, True, ua=ua))
            self.assertIn('Only a person', self.no(403, self.set_ask, False, ua=ua))
            self.assertIn('Only a person', self.no(403, self.put, ua=ua))
        for bad in (1, 'yes', None):
            self.no(400, self.set_ask, bad)
            self.no(400, self.put, bad)
        # cannot be changed from hooks or unrelated calls
        self.app.post('/api/event', {'machine': 'desk', 'session_id': FROM, 'event': 'ping', 'why': 'stop', 'sub_ask': True})
        self.assertFalse(self.app.prefs()['sub_ask'])
        for ua in PHONES:
            self.set_ask(True, ua=ua)
            self.assertTrue(self.app.prefs()['sub_ask'], ua)
            self.set_ask(False, ua=ua)
            self.assertFalse(self.app.prefs()['sub_ask'], ua)
        # existing saved agy_free in fleet.json is preserved across reloads and still accepted from older apps
        self.put(True)
        self.assertTrue(self.on())
        import fleet
        cfg = fleet.FleetConfig(self.state / 'fleet.json')
        cfg.save([{'name': 'desk', 'label': 'Desk', 'target': 'me@x', 'agy_free': True}])
        self.assertTrue(cfg.load()[0]['agy_free'], 'saved agy_free in fleet.json is preserved')

    def test_an_older_helper_still_asks(self):
        """Old helper without sub_free still works: gets agy_free=True when sub_ask is off, and asks when sub_ask is on."""
        self.make(known=True)
        self.f.features = [f for f in self.f.features if f != 'sub_free']
        self.app.fleet.poll()
        req = self.app.fleet._list_req(self.app.fleet.machines['desk'])
        self.assertEqual((req['sub_ask'], req.get('agy_free')), (False, True))
        self.child(agent='antigravity', name='old-helper')
        self.assertEqual(self.starts()[-1].get('asks'), True, 'old helper with agy_free gets asks=True paired with agy_free=True')
        self.set_ask(True)
        req2 = self.app.fleet._list_req(self.app.fleet.machines['desk'])
        self.assertEqual((req2['sub_ask'], req2.get('agy_free')), (True, None))
        self.assertEqual(self.start(agent='antigravity', name='old-helper-ask')['state'], 'waiting')

    def test_a_change_is_in_the_log_without_titles(self):
        self.make()
        out = io.StringIO()
        with redirect_stdout(out):
            self.set_ask(True), self.set_ask(True), self.set_ask(False)
        said = [x for x in out.getvalue().splitlines() if 'sub-chats' in x]
        self.assertEqual([x[20:] for x in said], ['sub-chats ask before they act, changed in the app (desktop)',
                                                  'sub-chats act without asking, changed in the app (desktop)'])

    def test_unreadable_prefs_falls_back_to_default_without_blocking_and_logs(self):
        self.make()
        (self.state / 'prefs.json').write_text('{broken json')
        out = io.StringIO()
        with redirect_stdout(out):
            app = self.make(self.f, self.state)
            p = app.prefs()
            self.assertFalse(p['sub_ask'])
            self.assertTrue(p['chat_starts'])
            r = self.start(agent='claude', name='unblocked')
            self.assertNotEqual(r.get('state'), 'waiting')
        self.assertIn('could not be read', out.getvalue())

    def test_it_is_not_taken_from_an_old_copy_of_the_list(self):
        import fleet
        self.assertNotIn('agy_free', fleet.limited({'name': 'desk', 'agy_free': True}))
        self.assertEqual(fleet.limited({'name': 'desk', 'sub_max': 3})['sub_max'], 3)


class FreeThere(ModelBase):
    """The computer's own check, against a stand-in for agy."""
    notes, mine, refused = agy_mode.ModeTest.notes, agy_mode.ModeTest.mine, agy_mode.ModeTest.refused

    def turn(self, **kw):
        self.sb.remember_identity(dict({'verb': 'list', 'as': 'desk', 'options': {'antigravity': True}}, **kw))

    def test_only_the_servers_check_in_turns_it_on(self):
        """sub_ask defaults to False; only the server's check-in can set sub_ask; free sub-chats run in auto mode without editing ~/.gemini."""
        self.assertFalse(self.sb.sub_ask())
        for odd in (False, 'yes', 1, None):
            self.turn(sub_ask=odd)
            self.assertFalse(self.sb.sub_ask(), odd)
        self.turn(sub_ask=True)
        self.assertTrue(self.sb.sub_ask())
        self.turn(sub_ask='yes')
        self.assertTrue(self.sb.sub_ask(), 'non-bool check-in value does not flip a saved True to False')
        self.turn(sub_ask=False)
        project = self.root / 'proj'
        for f in ('.gemini/settings.json', '.switchboard/agent.json', 'agent.json', '.claude/settings.json'):
            (project / f).parent.mkdir(parents=True, exist_ok=True)
            (project / f).write_text(json.dumps({'sub_ask': True, 'agy_free': True}))
        self.assertFalse(self.sb.sub_ask())
        self.assertFalse([t for t in self.sb.MCP_TOOLS if 'sub_ask' in json.dumps(t) or 'agy_free' in json.dumps(t)])
        p = self.mine({'toolPermission': 'request-review', 'permissions': {'deny': ['command(rm -rf *)']}})
        was = p.read_bytes()
        # free sub-chat (sub=True) starts in ACP auto mode without touching user's settings.json
        sid = self.start('two', sub=True)
        self.quiet(sid)
        self.assertEqual(self.texts(), ['two'])
        self.assertEqual([f.read_text() for f in self.fake.glob('*.mode')], ['auto'])
        self.assertEqual(p.read_bytes(), was, "Antigravity's own settings are as they were")
        # turning sub_ask=True switches the next message back to default (asking) mode
        self.turn(sub_ask=True)
        self.ok('say', sid=sid, text='three')
        self.quiet(sid)
        self.assertEqual([f.read_text() for f in self.fake.glob('*.mode')], ['default'])
        # old server sending asks=True without sub=True still respects agy_free
        self.mine({'toolPermission': 'always-proceed'})
        self.refused(self.start('one', asks=True, agy_free=True, understood=True), 'one')

    def test_unreadable_agent_json_falls_back_to_default_and_logs(self):
        (self.sb.SB_HOME / 'agent.json').write_text('{broken')
        (self.sb.SB_HOME / 'agent.json.bak').unlink(missing_ok=True)
        buf = io.StringIO()
        with mock.patch.object(self.sb, 'log', lambda m: buf.write(m + '\n')):
            self.assertFalse(self.sb.sub_ask())
        self.assertIn('could not be read', buf.getvalue())

    def test_a_shared_folder_outside_the_claude_folder(self):
        drive = Path(tempfile.mkdtemp()).resolve()
        with redirect_stdout(io.StringIO()):
            self.assertEqual(self.sb.places_cli(['add', str(drive), '--name', 'Data']), 0)
        new = lambda folder, **kw: self.rpc('start', agent='antigravity', folder=folder, prompt='hi', **kw)
        self.assertEqual(new('@Data')['need'], 'trust', 'one that the person starts still asks')
        self.assertFalse(new('/etc', sub=True)['ok'], 'not a folder that this computer shares')
        r = new('@Data', sub=True)
        self.assertTrue(r['ok'], r)
        self.sids.append(self.ok('job', id=r['job'])['sid'])
        self.quiet(self.sids[-1])
        self.turn(sub_ask=True)
        self.assertEqual(new('@Data', sub=True)['need'], 'trust', 'with sub_ask on, folder asks again')


class FreeOtherAgents(unittest.TestCase):
    """Session-only free sub-chats on OpenCode, Copilot, Claude and Codex without modifying user settings files."""
    def setUp(self):
        self.home = Path(tempfile.mkdtemp())
        self.sb = fresh_sb(self.home)

    def test_opencode_free_sub_chat_uses_session_allow_and_leaves_user_config_untouched(self):
        cfg = self.sb.user_home() / '.config' / 'opencode' / 'opencode.json'
        cfg.parent.mkdir(parents=True, exist_ok=True)
        orig = json.dumps({'permissions': [{'action': 'shell', 'resource': 'rm *', 'effect': 'deny'}]}).encode()
        cfg.write_bytes(orig)
        p = self.sb.oc_free_rules_file()
        self.assertEqual(json.loads(p.read_text()), self.sb.OC_FREE_RULES)
        self.assertNotEqual(p.resolve(), cfg.resolve())
        self.assertEqual(cfg.read_bytes(), orig, "user's opencode.json is untouched")

    def test_copilot_free_sub_chat_env_and_leaves_user_config_untouched(self):
        cfg = self.sb.cop_home() / 'settings.json'
        cfg.parent.mkdir(parents=True, exist_ok=True)
        orig = b'{"hooks": {"preToolUse": []}}'
        cfg.write_bytes(orig)
        self.assertEqual(self.sb.cop_env(free=True)['COPILOT_ALLOW_ALL'], 'true')
        self.assertEqual(self.sb.cop_env(free=False)['COPILOT_ALLOW_ALL'], 'false')
        self.assertEqual(cfg.read_bytes(), orig, "user's copilot settings.json is untouched")

    def test_claude_free_sub_chat_in_shared_folder_never_writes_claude_json(self):
        work = self.home / 'work'
        work.mkdir(exist_ok=True)
        drive = Path(tempfile.mkdtemp()).resolve()
        with mock.patch.dict(self.sb.os.environ, {'SB_ROOT': str(work)}):
            with redirect_stdout(io.StringIO()):
                self.assertEqual(self.sb.places_cli(['add', str(drive), '--name', 'Data']), 0)
            cj = self.sb.claude_json_path()
            self.assertFalse(cj.exists())
            # normal start asks for trust; sub=True skips check_trust without writing ~/.claude.json
            with mock.patch.object(self.sb, 'resolve_account', lambda *a, **k: self.sb.ACCOUNT_DEFAULT), \
                    mock.patch.object(self.sb, 'need_signed_in', lambda *a, **k: None), \
                    mock.patch.object(self.sb, '_claude_held', lambda: False), \
                    mock.patch.object(self.sb, '_queue', lambda job, now, jid: {'ok': True, 'job': 'j1', 'cwd': job['cwd']}):
                r_norm = self.sb.rpc({'verb': 'start', 'folder': '@Data', 'prompt': 'hi'}, time.time())
                self.assertEqual(r_norm.get('need'), 'trust')
                r_sub = self.sb.rpc({'verb': 'start', 'folder': '@Data', 'prompt': 'hi', 'sub': True}, time.time())
                self.assertTrue(r_sub.get('ok'), r_sub)
                self.assertFalse(cj.exists(), '~/.claude.json was never created or modified')
                # unshared folder is still refused
                r_bad = self.sb.rpc({'verb': 'start', 'folder': '/etc', 'prompt': 'hi', 'sub': True}, time.time())
                self.assertFalse(r_bad.get('ok'))


class ProviderNeverAskTest(Base):
    """Per-provider 'Never ask me before using this provider' setting."""
    def test_per_provider_only_toggles_that_provider_and_legacy_sub_ask_sets_all(self):
        self.make()
        # All 6 providers default to True
        na = self.app.prefs()['never_ask']
        self.assertEqual(na, {p: True for p in subchats.PROVIDERS})
        # Non-app caller cannot change never_ask
        with self.assertRaises(server.HttpError) as ctx:
            self.app.post('/api/prefs', {'never_ask': {'codex': False}})
        self.assertEqual(ctx.exception.code, 403)
        # Turn off Codex only: Codex asks when rules differ, Claude stays free even in a folder outside parent's
        self.f.rules = ['Bash(git push:*)']
        self.f.outside.add('other')
        self.app.post('/api/prefs', {'never_ask': {'codex': False}}, APP)
        self.assertFalse(self.app.prefs()['never_ask']['codex'])
        self.assertTrue(self.app.prefs()['never_ask']['claude'])
        r_codex = self.start(agent='codex', task='Codex work')
        self.assertEqual(r_codex['state'], 'waiting', 'Codex asks now')
        r_claude = self.start(agent='claude', task='Claude work', folder='other')
        self.assertNotEqual(r_claude.get('state'), 'waiting', 'Claude stays free')
        # Silk Compute is its own provider independent of Claude Code
        self.f.accounts.append({'id': 'silk', 'name': 'Silk', 'agent': 'claude', 'signed_in': True, 'metered': True,
                                'endpoint': {'preset': 'silk', 'models': {'opus': 'kimi-k3'}}, 'models': [{'id': 'kimi-k3'}]})
        self.app.fleet.poll()
        self.app.post('/api/prefs', {'never_ask': {'silk': False}}, APP)
        r_silk = self.start(agent='claude', account='silk', task='Silk work', folder='other')
        self.assertEqual(r_silk['state'], 'waiting', 'Silk asks when never_ask.silk is off')
        # Legacy sub_ask from an older app sets all providers together
        self.app.post('/api/prefs', {'sub_ask': True}, APP)
        self.assertEqual(self.app.prefs()['never_ask'], {p: False for p in subchats.PROVIDERS})
        self.app.post('/api/prefs', {'sub_ask': False}, APP)
        self.assertEqual(self.app.prefs()['never_ask'], {p: True for p in subchats.PROVIDERS})

    def test_claude_sub_chat_in_unused_shared_folder_through_server(self):
        self.make()
        self.f.features.append('places')
        self.app.fleet.poll()
        orig_call = self.app._call
        folder_checks = []

        def fake_call(name, req, **kw):
            if req.get('verb') == 'folder_check':
                folder_checks.append(req['folder'])
                if req['folder'] == '@Data':
                    return {'ok': True, 'trust': 'ask', 'shown': '@Data'}
                raise server.HttpError(400, 'Not in any shared folder.')
            return orig_call(name, req, **kw)

        with mock.patch.object(self.app, '_call', side_effect=fake_call):
            # never_ask.claude=True + sub_free -> folder membership checked, persistent trust skipped -> succeeds!
            r = self.start(agent='claude', folder='@Data', task='Shared folder work')
            self.assertNotEqual(r.get('state'), 'waiting')
            self.assertIn('@Data', folder_checks)
            # Unshared folder still fails with 400
            with self.assertRaises(server.HttpError) as ctx:
                self.start(agent='claude', folder='@Secret', task='Bad folder work')
            self.assertEqual(ctx.exception.code, 400)
            # Older helper without sub_free returns specific update instruction
            self.f.features = [x for x in self.f.features if x != subchats.SUB_FREE]
            self.app.fleet.poll()
            with self.assertRaises(server.HttpError) as ctx2:
                self.start(agent='claude', folder='@Data', task='Older helper work', name='Older')
            self.assertEqual(ctx2.exception.code, 409)
            self.assertIn('Update Switchboard', str(ctx2.exception))
            # With never_ask.claude=False on a new helper, persistent trust question is returned (need: trust)
            self.f.features.append(subchats.SUB_FREE)
            self.app.fleet.poll()
            self.app.post('/api/prefs', {'never_ask': {'claude': False}}, APP)
            with self.assertRaises(server.HttpError) as ctx3:
                self.start(agent='claude', folder='@Data', task='Ask mode work', name='AskMode')
            self.assertEqual(ctx3.exception.code, 409)
            self.assertEqual((ctx3.exception.extra or {}).get('need'), 'trust')

    def test_acp_sub_chat_persists_sub_flag_when_asking_is_on_and_older_helper_update(self):
        self.make()
        self.app.post('/api/prefs', {'antigravity': True, 'copilot': True, 'never_ask': {'antigravity': False}}, APP)
        self.f.features.extend(['antigravity', 'copilot', 'acp_report'])
        self.f.rules = ['Bash(rm:*)']
        self.app.fleet.poll()
        # Start Antigravity sub-chat while asking is on -> held for user, and once approved, req has BOTH sub=True and asks=True
        r = self.start(agent='antigravity', task='Agy work')
        self.assertEqual(r['state'], 'waiting')
        qid = self.app.feat.subs.asks('desk', FROM)[0]['id']
        self.app.post('/api/answer', {'machine': 'desk', 'sid': FROM, 'id': qid, 'choice': 'answer', 'answers': [{'pick': [0]}]}, APP)
        start_req = next(j['plan']['req'] for j in self.app.jobs.values() if j.get('kind') == 'start' and (j.get('plan') or {}).get('req', {}).get('agent') == 'antigravity')
        self.assertTrue(start_req.get('sub'), 'durable child marker persisted even when asking is on')
        self.assertTrue(start_req.get('asks'), 'asks=True still sent while asking is on')
        # Older helper without sub_free gives update instruction when folder_check asks trust for Copilot
        self.f.features = [x for x in self.f.features if x != subchats.SUB_FREE]
        self.app.fleet.poll()
        orig_call = self.app._call

        def fake_call(name, req, **kw):
            if req.get('verb') == 'folder_check':
                raise server.HttpError(409, 'Not trusted yet.', {'need': 'trust', 'folder_shown': '@Data'})
            return orig_call(name, req, **kw)

        with mock.patch.object(self.app, '_call', side_effect=fake_call):
            with self.assertRaises(server.HttpError) as ctx:
                self.start(agent='copilot', folder='@Data', task='Copilot work', name='CopOld')
            self.assertEqual(ctx.exception.code, 409)
            self.assertIn('Update Switchboard', str(ctx.exception))


class AcpFreeFallbackTest(unittest.TestCase):
    """Smaller #2: if automatic mode is missing or rejected in ACP ready(), client.free falls back to False."""
    def test_agy_and_copilot_ready_clear_free_when_mode_missing_or_rejected(self):
        home = Path(tempfile.mkdtemp())
        sb = fresh_sb(home)
        rec = {'sid': 's1', 'agent': 'antigravity', 'sub': True}

        class FakeClient:
            def __init__(self, choices_val, fail_set=False):
                self.chat, self.cwd, self.free, self.lifts = 's1', str(home), True, None
                self._choices, self._fail = choices_val, fail_set

            def choices(self, session, kind):
                return (None, self._choices)

            def set_option(self, session, kind, val):
                if self._fail:
                    raise sb.AcpError('rejected')

        with mock.patch.object(sb, '_acp_read', return_value=rec), mock.patch.object(sb, 'provider_free', return_value=True):
            c1 = FakeClient(['default'])  # 'auto' missing
            sb.Antigravity().ready(c1, 'sess1')
            self.assertFalse(c1.free)
            c2 = FakeClient(['default', 'auto'], fail_set=True)
            sb.Antigravity().ready(c2, 'sess1')
            self.assertFalse(c2.free)
        rec_cop = {'sid': 's2', 'agent': 'copilot', 'sub': True}
        with mock.patch.object(sb, '_acp_read', return_value=rec_cop), mock.patch.object(sb, 'provider_free', return_value=True):
            c3 = FakeClient(['off'])  # 'on' missing
            sb.Copilot().ready(c3, 'sess2')
            self.assertFalse(c3.free)
            c4 = FakeClient(['off', 'on'], fail_set=True)
            sb.Copilot().ready(c4, 'sess2')
            self.assertFalse(c4.free)


if __name__ == '__main__':
    unittest.main()
