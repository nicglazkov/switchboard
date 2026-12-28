"""Server follow-up. No network, helpers or real voice sessions."""
import io
import json
import os
import sys
import tempfile
import threading
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]
SERVER = ROOT / 'server'
MODULES = 'activity addresses alerts apns board_stream bonjour budget carryon changes chatnames downloads durable failover features flags fleet homestate leftovers library logfile master phones projects releases schedules selfupdate server sleep syncfiles todo voice winhome'.split()
if not all((SERVER / (name + '.py')).is_file() for name in MODULES):
    raise unittest.SkipTest('Server sources not in this copy')
sys.path.insert(0, str(SERVER))
import activity, addresses, alerts, apns, board_stream, bonjour, budget, carryon, changes, chatnames, downloads, durable, failover, features, flags, fleet
import homestate, leftovers, library, logfile, master, phones, projects, releases, schedules, selfupdate
import server, sleep, syncfiles, todo, voice, winhome

SID = '12345678-1234-1234-1234-123456789abc'
Error = server.HttpError


class Server47(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.app = mock.Mock(state_dir=self.root)
        self.app.clock.return_value = 100
        self.app._machine.side_effect = lambda x: x if isinstance(x, str) else x['machine']
        self.app.fleet.state = {}
        self.app.fleet.lock = threading.RLock()

    def test_spend_requires_a_week_and_retries_same_data(self):
        f = fleet.Fleet([dict(name='one', target='local')])
        path = self.root / 'spend.json'
        report = dict(total=2, chats=[])
        path.write_text(json.dumps(dict(one=report)))
        f.keep_spend(path)
        f._since = 10
        self.assertEqual(f.spend_view()['reports'], {})
        f._spend_asked['one'] = dict(week=10)
        with mock.patch.object(durable, 'put', side_effect=OSError()):
            f._spend_got('one', report, 11)
        f._spend_got('one', report, 12)
        self.assertEqual(json.loads(path.read_text())['one']['since'], 10)

    def test_unrepresentable_spend_week_is_not_a_live_sample(self):
        f = fleet.Fleet([dict(name='one', target='local')])
        path = self.root / 'spend.json'
        path.write_text(json.dumps(dict(one=dict(total=2, chats=[], since=10**400, at=10))))
        f.keep_spend(path)
        f._since = 10.0
        self.assertEqual(f.spend_view()['reports'], {})
        self.assertIsNone(fleet._num(10**400))
        self.assertIsNone(fleet._num(float('inf')))

    def test_malformed_usage_times(self):
        self.assertIsNone(fleet.merge_limits([dict(seven_day=5, seven_day_reset='bad')], 100)['seven_day_reset'])
        for bad in (10**400, 'inf'):
            self.assertIsNone(fleet.WeekHistory._week(dict(reset=bad, samples=[])))

    def test_title_cannot_grant_lineage(self):
        t = features.Threads(self.app)
        t.store = lambda: dict(auto={}, links={}, unlinked={})
        chats = dict(a=dict(machine='m', title='Kitchen remodel', started=1, ended=2, cwd='/a'),
                     b=dict(machine='m', title='Kitchen remodel (fresh)', started=500, cwd='/b'))
        self.assertEqual(t.parents(chats)['b'], ('a', 'same-topic'))
        for k in chats:
            t.subs = mock.Mock(links={k: {}})
            self.assertNotIn('b', t.parents(chats))

    def test_late_shared_files_load_and_rollback(self):
        shared = syncfiles.SharedFiles(self.app, Error)
        shared.mem.loaded = False
        shared.file.write_text(json.dumps(dict(history={'old': [dict(batch_id='previous')]})))
        fid = next(iter(syncfiles.FIXED_IDS))
        shared.set_mode(dict(id=fid, mode='shared'), 'web')
        self.assertIn('old', json.loads(shared.file.read_text())['history'])
        with mock.patch.object(shared.mem, 'save', side_effect=OSError()), self.assertRaises(OSError):
            shared.set_mode(dict(id=fid, mode='only_here'), 'web')
        self.assertEqual(shared.state['modes'][fid], 'shared')
        with mock.patch.object(shared.mem, 'need', side_effect=OSError()), mock.patch.object(shared, '_resolve_plan') as rpc:
            with self.assertRaises(OSError):
                shared.apply({}, 'web')
            rpc.assert_not_called()

    def test_too_many_stops_checked_before_busy(self):
        self.app.reaper = features.Reaper(self.app, self.root)
        with self.assertRaises(ValueError):
            features.Features._stop_checked(self.app, [dict(machine='m', sid=SID)] * 101, 'idle')
        self.app.busy.assert_not_called()

    def test_stop_requires_proof(self):
        jobs = master.MasterJobs(self.app, Error, None)
        self.app._call.return_value = dict(state='error')
        with self.assertRaises(Error):
            jobs._confirm_stop(dict(machine='m', job='j'))
        self.app._call.return_value['unstarted'] = True
        jobs._confirm_stop(dict(machine='m', job='j'))

    def test_wake_while_starting(self):
        f = failover.Failover(self.app, self.root, Error)
        f.mem.need()
        f.data['forks']['f'] = dict(id='f', state='starting', orig_machine='m', orig_label='M', orig_woke=False, warning='')
        f._online = lambda m: True
        f._state = lambda m: dict(features=[])  # an older helper, which has no push guard
        f.reconnect()
        self.assertTrue(f.data['forks']['f']['orig_woke'])
        self.assertEqual(f.data['forks']['f']['state'], 'starting')
        f.mem.dirty = True
        f._round()
        self.assertFalse(f.mem.dirty)

    def test_busy_move_keeps_approval(self):
        a = self.app
        a.fleet.state = {m: dict(features=['move_whole']) for m in ('src', 'dst')}
        a._chat_agent.return_value = 'codex'
        a._chat_account.return_value = None
        a.jobs_lock = threading.Lock()
        rid = 'request1'
        a._move_asks = {rid: (('src', SID, 'dst', 'codex', '~p', None), 'bound')}
        body = dict(machine='src', sid=SID, to='dst', folder='~p', request_id=rid, trust=True)
        a.busy_need.return_value = {'need': 'busy'}
        server.App.continue_chat(a, body)
        self.assertIn(rid, a._move_asks)
        a.busy_need.return_value = None
        a.check_folder.return_value = None
        server.App.continue_chat(a, body)
        self.assertTrue(a._submit.call_args.args[2]['trust'])
        self.assertEqual(a._submit.call_args.args[2]['account'], 'bound')

    def test_backup_failed_swap_preserves_last_copy(self):
        path = self.root / 'a'
        path.write_bytes(b'{}')
        bak = self.root / 'a.bak'
        bak.write_bytes(b'{"old":1}')
        with mock.patch.object(durable, '_swap', side_effect=OSError()):
            self.assertFalse(durable.backup(path))
        self.assertEqual(bak.read_bytes(), b'{"old":1}')
        self.assertFalse(list(self.root.glob('*.tmp')))

    def test_todo_touch_and_retry_empty_marks(self):
        t = todo.Todo(self.app, None, None, Error, None)
        t.lists['m/s'] = dict(rev=1, seen=-todo.SEEN_KEEP, items=[])
        t._changed('m/s')
        self.assertEqual(t.lists['m/s']['seen'], 100)
        t.pushed['m/s'] = (['old'], 1)
        t.where = lambda: {}
        t._marks = lambda *args: []
        self.app._session.return_value = ({'online': True}, {})
        self.app.fleet.state['m'] = dict(features=[todo.HELPER])
        self.app._call.side_effect = [Error(502, 'offline'), {}]
        t.push('m/s')
        self.assertEqual(t.pushed['m/s'][0], ['old'])
        t.push('m/s')
        self.assertEqual(t.pushed['m/s'][0], [])

    def test_spoken_words_keep_wait_ticket(self):
        v = voice.Voice(self.app)
        owner = ('web', None, 'a' * 16, True)
        token = v.keep(owner, dict(job='j', machine='m', watch=True), 'Wait')['ticket']
        self.app.job.return_value = dict(state='running')
        for _ in range(2):
            r = v.turn(dict(op='board', session=owner[2], text='another paragraph', ticket=token), 'web', None, '')
            self.assertEqual((r.get('watch'), r.get('ticket')), (True, token))
            self.assertIn(token, v.tickets)

    def test_schedule_later_failure_still_submits_first(self):
        s = schedules.Schedules(self.app, mock.Mock(), Error)
        s.later.new_id.side_effect = ['a', 'b']
        s.items = [dict(id=k, machine='m', plan=dict(req=dict(prompt='Work')), enabled=True,
                        next_at=100, rule=dict(kind='once', at=100)) for k in 'ab']
        s._is_running = lambda sc: False
        s._budget_block = lambda *args: None
        s._save = mock.Mock(side_effect=[None, OSError()])
        s.tick()
        s.later.add.assert_called_once()
        self.assertEqual(s.later.add.call_args.kwargs['lid'], 'a')
        self.assertTrue(s.items[1]['enabled'])
        self.assertNotIn('active_later', s.items[1])

    def test_schedule_options_and_stale_edit(self):
        s = schedules.Schedules(self.app, mock.Mock(), Error)
        sc = dict(id='a', machine='m', plan=dict(req=dict(prompt='Work', folder='p', effort='high', trust=True)))
        s.items = [sc]

        def build(body, origin):
            self.assertFalse(s.lock._is_owned())
            self.assertEqual(body['effort'], 'high')
            self.assertNotIn('trust', body)
            sc['enabled'] = False
            return 'm', dict(req=body)
        self.app.build_new_plan.side_effect = build
        with self.assertRaises(Error):
            s.post(dict(op='update', id='a', folder='new'))
        self.assertEqual(s.items[0]['plan']['req']['folder'], 'p')
        self.assertFalse(s.items[0]['enabled'])

    def test_stale_fleet_answer(self):
        a = self.app.fleet
        a.state['m'] = dict(asked=10, online=True)
        fleet.Fleet.store(a, 'm', dict(asked=9, online=False))
        self.assertTrue(a.state['m']['online'])

    def test_project_exception_releases_busy(self):
        p = projects.Projects(self.app, self.root, Error)
        p.busy.add('m')
        p.cfg = mock.Mock(side_effect=ValueError())
        with self.assertRaises(ValueError):
            p._refresh_one('m')
        self.assertFalse(p.busy)

    def test_reconnected_library_tool_stays(self):
        lib = library.Library(self.app, Error)
        lib.d['machines']['m'] = ['editor']
        lib._drop('m', 'editor')
        self.app._call.assert_not_called()

    def test_address_spawn_failure(self):
        a = addresses.Addresses(123)
        with mock.patch.object(threading.Thread, 'start', side_effect=RuntimeError()):
            a.get()
        self.assertFalse(a._busy)

    def test_newer_terminal_probe_wins(self):
        r = features.Reaper(self.app, self.root, has_hub=lambda: False)
        r._hear(10, lambda: ['a'])
        r._hear(5, lambda: ['b'])
        self.assertEqual(r._open, (10, {'a'}))

    def test_voice_rpc_runs_unlocked_and_lost_end_keeps_lease(self):
        v = voice.VoicePlan(self.app, Error, self.app.clock)
        body = dict(machine='m', sid=SID, session='a' * 32, op='start', confirmed=True, sdp='v=0')
        locked = []

        def call(*args, **kw):
            locked.append(v.lock.locked())
            self.app.clock.return_value = 120
            return {'ok': True}
        self.app._call.side_effect = call
        v.post(body, 'iPhone')
        self.assertEqual(locked, [False])
        self.assertEqual(v.until, 180)
        self.app._call.side_effect = TimeoutError()
        with self.assertRaises(Error):
            v.post(dict(body, op='end'), 'iPhone')
        self.assertIsNotNone(v.owner)
        other = dict(body, session='b' * 32)
        self.app._call.side_effect = None
        self.app._call.return_value = {'ok': True}
        with self.assertRaises(Error):
            v.post(other, 'iPhone')
        self.assertEqual(self.app._call.call_count, 2)
        self.app.clock.return_value = 180
        v.post(other, 'iPhone')
        self.assertEqual(self.app._call.call_count, 3)

    def test_wake_network_outside_global_lock(self):
        w = sleep.Wakes(self.app, Error)
        def ask(*args):
            self.assertFalse(w.lock.locked())
            return {'asleep': False}
        w.ask = ask
        w.post(dict(machine='m', sid=SID, how='whole'))

    def test_restore_merges_same_top_and_failed_pack_keeps_old(self):
        a, b = self.root / 'a', self.root / 'b'
        a.mkdir()
        b.mkdir()
        (a / 'x').touch()
        (b / 'y').touch()
        out = self.root / 'out'
        out.write_bytes(b'old')
        with mock.patch.object(os, 'listdir', side_effect=PermissionError()), self.assertRaises(homestate.Refused):
            homestate.pack(a, b, out)
        self.assertEqual(out.read_bytes(), b'old')
        homestate._move_staged(a, b)
        self.assertEqual({x.name for x in b.iterdir()}, {'x', 'y'})

    def test_pin_signature_and_handle_bad_ascii(self):
        bad = mock.Mock()
        bad.close = mock.Mock()
        with self.assertRaises(OSError):
            releases._SecureRedirect().redirect_request(None, bad, 302, '', {}, 'http://example.test/')
        with self.assertRaises(ValueError):
            releases.asset('a/b', '../x', 'f')
        opener = mock.Mock(side_effect=[io.BytesIO(b'{"version":"1.2.3","files":{}}'), io.BytesIO(b"\xff")])
        self.assertIsNone(releases.latest('a/b', opener)['sig'])
        self.assertIn('/download/v1.2.3/', opener.call_args.args[0].full_url)

    def test_progress_retries_sharing_violation(self):
        state = selfupdate.State(self.root)
        state.ours = lambda: True
        err = OSError()
        err.winerror = 32
        with mock.patch.object(os, 'replace', side_effect=[err, None]) as swap:
            state.put(step='server')
        self.assertEqual(swap.call_count, 2)

    def test_settings_log_and_download_timeout(self):
        for name in ('remote_runs.json', 'paired.json', 'roster-state.json.bak'):
            self.assertTrue(leftovers.SETTINGS.fullmatch(name))
        f = self.root / 'log'
        f.write_text('test')
        self.assertEqual(logfile.tail(f, 0), [])
        self.assertGreater(downloads.Handler.timeout, 0)

    def test_old_client_account_rejected_before_rpc(self):
        a = self.app
        a.ACCOUNT_OPS, a.ACCOUNT_FIELDS = server.App.ACCOUNT_OPS, server.App.ACCOUNT_FIELDS
        a.fleet.state['m'] = dict(features=[fleet.ACCOUNTS_FEATURE])
        a._check_term_client.side_effect = Error(409, 'update first')
        with self.assertRaises(Error):
            server.App.accounts_op(a, dict(machine='m', op='login'), 'test')
        a._call.assert_not_called()

    def test_activity_duplicate_does_not_prune(self):
        a = activity.Activity(self.app, Error)
        a.mem.need()
        a.seen['event'] = 100
        with mock.patch.object(a, '_prune') as prune:
            a._record_many([], 'event')
            prune.assert_not_called()

    def test_one_pr_scan_for_board(self):
        c = changes.Changes(self.app, self.root, Error)
        rows = [dict(sid=k, status='busy', cwd='p', git=dict(branch='main')) for k in 'ab']
        self.app.fleet.state['m'] = dict(sessions=rows)
        c.prs = {'m/repo': dict(branch='main', folders=['p'], pr=dict(number=1))}
        with mock.patch.object(c, '_known', side_effect=AssertionError('rescanned')):
            c.decorate(dict(machines=[dict(name='m', sessions=rows)]))
        for row in rows:
            self.assertEqual(row['git']['shared'], 1)
            self.assertEqual(row['git']['pr']['number'], 1)

    def test_retry_rolls_back_only_known_refusal(self):
        jobs = master.MasterJobs(self.app, Error, None)
        jobs._pins = lambda *a: ('a', 'b')
        jobs._machine_room = lambda *a: (True, None, {})
        jobs._must_queue = lambda j: False
        jobs._event = mock.Mock()
        jobs._save = mock.Mock()
        for unclear in (True, False):
            w = dict(id='w', state='done', machine='m', sid=SID, report='keep me')
            err = Error(502, 'offline')
            err.maybe_delivered = unclear
            self.app._call.side_effect = err
            jobs._finish(dict(state='running'), w, dict(head='a', base_head='b'), 'failed', 'check')
            self.assertEqual(w['state'], 'working' if unclear else 'done')
            if not unclear:
                self.assertEqual(w['report'], 'keep me')
                self.assertNotIn('retry_ticket', w)

    def test_remove_only_clean_confirmed_review(self):
        jobs = master.MasterJobs(self.app, Error, None)
        jobs._finish = mock.Mock()
        for dirty in (True, False):
            calls = []
            def rpc(m, req, **kw):
                calls.append(req['verb'])
                return dict(open=False, at=100, dirty=dirty, repo='r', head='h', branch='b')
            self.app._call.side_effect = rpc
            c = dict(machine='m', sid=SID, status='checking', since=90, worktree='wt', branch='b', head='h')
            jobs._poll_check(dict(repo='r', base_branch='main'), None, c,
                             {'m': dict(online=True, sessions=[dict(sid=SID, status='idle')])})
            self.assertEqual(calls, ['report', 'wt_status', 'stop'] + ([] if dirty else ['wt_remove']))

    def test_alert_id_survives_one_empty_snapshot(self):
        a = alerts.Alerts(self.app, Error, None)
        a.asked['k'] = dict(id='q', told=True, active=99)
        a._waiting('k', {}, {}, 99, 100, {}, False)
        self.assertEqual(a.asked['k']['id'], 'q')

    def test_forget_while_node_answers(self):
        p = phones.Phones(self.app, Error)
        store = {}
        self.app._load_json.side_effect = lambda f: store
        self.app._save_json.side_effect = lambda f, v, **kw: store.update(v)
        device = 'device123'
        def listing():
            p._remember([device], [])
            return {device: 'Phone'}
        p.listed = listing
        with self.assertRaises(Error):
            p.claim(device, 'token')
        self.assertIn(device, store['devices'])

    def test_name_delivery_claim_is_locked(self):
        a = self.app
        a._names_lock = threading.Lock()
        class Claims(dict):
            def __setitem__(self, key, value):
                assert a._names_lock.locked()
                super().__setitem__(key, value)
        a._name_tries, a._name_refused = Claims(), {}
        with mock.patch.object(threading.Thread, 'start'):
            server.App._deliver_name(a, dict(online=True), 'm/s', 'new')

    def test_save_result_belongs_to_the_call(self):
        a = self.app
        a.jobs_lock = threading.Lock()
        a.jobs = {'j': {}}
        for error in (False, True):
            a._jobs_unsaved = False
            a._jobs_save.return_value = not error
            self.assertIs(server.App._set(a, 'j', out=error), not error)

    def test_push_router_is_ready_before_sender_is_published(self):
        p = server.Pushers(None)
        def build(*args):
            self.assertIsNone(p.apns)
            return 'ready'
        with mock.patch.object(p.m, 'Router', side_effect=build):
            p._use('sender')
        self.assertEqual(p.router, 'ready')

    def test_carry_snapshot_owns_jobs_lock(self):
        a = self.app
        a.jobs_lock = threading.Lock()
        class Jobs(dict):
            def items(self):
                assert a.jobs_lock.locked()
                return super().items()
        a.jobs = Jobs()
        carryon.CarryOn(a, 0).look(dict(machine='m', chat=dict(sid=SID)), 100)

    def test_failed_browse_does_not_resurrect_removed_account(self):
        a = self.app
        a.fleet.machines = {'m': {}}
        b = features.Browse(a, mock.Mock())
        b.idx['m'] = dict(rows={SID: dict(agent='codex', account=None)})
        def fail(*args, **kw):
            b.forget_own_codex()
            raise OSError()
        a._call.side_effect = fail
        self.assertFalse(b.refresh('m', force=True))
        self.assertFalse(b.idx['m']['rows'])

    def test_bad_input(self):
        flags.view(dict(now=dict(model=[], effort=['x'], perm={}), launch=dict(flags=1, other=42)))
        self.assertIsNone(chatnames.name_wrong(chatnames.name_clean('Work ' + chr(0x1f3f4) + chr(0xe0061)*20 + chr(0xe007f))))
        with mock.patch.dict(os.environ, {}, clear=True):
            self.assertIsNone(winhome.login())
        self.assertFalse(bonjour.reachable(mock.Mock(bind=['bad-ip'], origins=[])))
        v = voice.Voice(self.app)
        token = v.keep(('web', None, 'a'*16, False), dict(text='saved'), 'Send?')['ticket']
        for bad in ({}, dict(text=' '), dict(text=42), dict(ticket=['t']), dict(ticket=token, text=' ')):
            self.assertIn('say', v.turn(dict(session='a'*16, **bad), 'web', None, ''))
            self.assertIn(token, v.tickets)
        self.app.fleet.snapshot.assert_not_called()

    def test_bonjour_setup_failure_closes(self):
        zc = mock.Mock()
        with mock.patch.object(bonjour, '_lan_ip', side_effect=OSError()):
            bonjour.announce(42, None, lambda *a: None, which=lambda name: None, zeroconf=lambda: (None, lambda: zc))
        zc.close.assert_called_once()

    def test_curl_zero_and_gateway_http_error(self):
        import urllib.error
        a = mock.Mock()
        a._hidden.return_value = [], ''
        a.runner.return_value = mock.Mock(stdout='000', stderr='connection failed')
        self.assertEqual(apns.Apns._run(a, []), (0, 'connection failed'))
        a.url = 'https://example.test'
        a.signed.return_value = {}, b''
        stream = io.BytesIO(b'{}')
        a._open.side_effect = urllib.error.HTTPError(a.url, 400, 'invalid', {}, stream)
        apns.Gateway._run(a, {})
        self.assertTrue(stream.closed)

    def test_oversized_kit_stops_mid_stream(self):
        data = io.BytesIO(b'1234')
        data.headers = {}
        with mock.patch.object(selfupdate, 'MAX_KIT', 3), mock.patch.object(selfupdate, 'tls'), mock.patch.object(selfupdate.urllib.request, 'urlopen', return_value=data):
            with self.assertRaises(ValueError):
                selfupdate.download('https://example.test', self.root / 'kit', mock.Mock())

    def test_one_settings_read_per_budget_snapshot(self):
        b = budget.Budget(self.app, self.root, Error)
        self.app.fleet.limits.return_value = {}
        self.app.fleet.history = None
        with mock.patch.object(b, 'settings', wraps=b.settings) as reads:
            b.decorate({})
            reads.assert_called_once()

    def test_prefs_view_reads_once(self):
        a = self.app
        a.feat.get.return_value = None
        a._prefs_raw.return_value = {}
        a.prefs.return_value = {'compact_at': 90}
        a.push_state.return_value = {}
        a.push_ready = False
        a.options.side_effect = lambda: server.App.options(a)
        server.App.get(a, '/api/prefs')
        a._prefs_raw.assert_called_once()

    def test_stream_overlapping_readers_share_build_without_retaining_text(self):
        h = board_stream.History()
        waiting = threading.Event()
        class Pending(board_stream.Future):
            def result(self, *args, **kwargs):
                waiting.set()
                return super().result(*args, **kwargs)
        out = []
        def build():
            self.assertTrue(waiting.wait(3))
            return dict(v=1, note='private')
        def second():
            out.append(h.change(1, lambda: self.fail('second build'), ''))
        def first():
            worker.start()
            return build()
        worker = threading.Thread(target=second)
        with mock.patch.object(board_stream, 'Future', Pending):
            result = h.change(1, first, '')
        worker.join(3)
        self.assertEqual(out, [result])
        self.assertFalse(h.builds)

    def test_current_sent_completion_survives_other_activity(self):
        a = activity.Activity(self.app, Error)
        records = {'task': dict(state='done', done_at=99)}
        with mock.patch.object(activity, 'DEDUP_MAX', 2):
            a.observe_sent(records)
            for i in range(3):
                self.app.clock.return_value += 1
                a.record('done', 'Activity', 'test', dedup=str(i))
            a.observe_sent(records)
        self.assertEqual(sum(row['kind'] == 'sent' for row in a.items), 1)

    def test_no_rescan_per_todo_row(self):
        t = todo.Todo(self.app, None, None, Error, None)
        t.lists['m/a'] = dict(items=[dict(at=90, state='open')], seen=90, rev=1)
        t.where = lambda machines: {}
        rows = [dict(sid='a'), dict(sid='b')]
        with mock.patch.object(t, '_of', side_effect=AssertionError('rescanned')):
            t.mark([dict(name='m', sessions=rows)])
        self.assertEqual(rows[0]['todo']['open'], 1)
        self.assertNotIn('todo', rows[1])

    def test_backup_retired_only_on_confirmed_refusal(self):
        sync = syncfiles.SharedFiles(self.app, Error)
        fid = next(iter(syncfiles.FIXED_IDS))
        dest = dict(online=True, supported=True, label='D', error=None)
        sync._resolve_plan = lambda body: (fid, 'file', 'src', ['dst'], {'dst': dest}, {}, {}, 'hello')
        body = dict(source_sha256=syncfiles._sha256('hello'), expected={'dst': None})
        for code, expected in [(409, 0), (502, 1)]:
            self.app._call.side_effect = Error(code, 'error')
            sync.apply(body, 'web')
            self.assertEqual(len(list(sync.backup_dir.glob('*.json'))), expected)

    def test_note_keeps_project(self):
        self.app.fleet.machines = {'m': {}}
        s = syncfiles.SharedFiles(self.app, Error)
        s.project_notes = mock.Mock(return_value={'notes': []})
        with self.assertRaises(Error):
            s.review_note(dict(machine='m', action='project', project='p', note_id='a'*64), 'web')
        self.assertEqual(s.project_notes.call_args.args[0]['project'], ['p'])

    def test_machine_edit_serialized(self):
        app = server.App.__new__(server.App)
        app._machine_edits = threading.Lock()
        app._machines_post = lambda *args: self.assertTrue(app._machine_edits.locked())
        app.machines_view = lambda: self.assertFalse(app._machine_edits.locked())
        app.feat = mock.Mock()
        app.feat.later.tick.side_effect = app.machines_view
        app.machines_post(dict(op='sub_max'))
        app.feat.later.tick.assert_called_once()
        app._unlinking = set()
        app.fleet_open = lambda: True
        app.fleet = mock.Mock(machines={'m': dict(target='node:m')}, state={'m': {}})
        def hub(*args):
            self.assertFalse(app._machine_edits.locked())
            app.fleet.state['m'] = {}
        with mock.patch.object(server.nodes_mod, 'hub_call', side_effect=hub), self.assertRaises(Error):
            app.machines_post(dict(op='remove', machine='m'))
        self.assertFalse(app._unlinking)
        app.fleet.drop_machine.assert_not_called()

    def test_budget_created_under_lock(self):
        f = features.Features.__new__(features.Features)
        f.budget_lock = threading.Lock()
        f.app, f.cfg_dir, f._http_error, f.budgets = self.app, self.root, Error, {}
        with mock.patch.object(budget, 'Budget', side_effect=lambda *a, **kw: f.budget_lock.locked()):
            self.assertTrue(f.budget_for('account2'))

    def test_start_refusal_frees_voice_slot_but_lost_answer_does_not(self):
        body = dict(machine='m', sid=SID, session='a'*32, op='start', confirmed=True, sdp='v=0')
        for exc, held in [(Error(400, 'refused'), False), (TimeoutError(), True)]:
            v = voice.VoicePlan(self.app, Error)
            self.app._call.side_effect = exc
            with self.assertRaises(Error):
                v.post(body, 'iPhone')
            self.assertEqual(bool(v.owner), held)

    def test_poll_gate_skips_overlap_and_recovers_after_spawn_failure(self):
        gate, work = threading.Lock(), mock.Mock()
        with mock.patch.object(server.threading, 'Thread') as thread:
            thread.return_value.start.side_effect = RuntimeError()
            with self.assertRaises(RuntimeError):
                server._start_after_poll(gate, work)
            self.assertFalse(gate.locked())
            thread.return_value.start.side_effect = None
            server._start_after_poll(gate, work)
            server._start_after_poll(gate, work)
            self.assertEqual(thread.call_count, 2)
            thread.call_args.kwargs['target']()
            work.assert_called_once_with()
            self.assertFalse(gate.locked())

    def test_schedule_reserves_run_until_the_queue_has_it(self):
        later = mock.Mock(items=[], lock=threading.RLock())
        later.new_id.return_value = 'first'
        s = schedules.Schedules(self.app, later, Error)
        s._budget_block = lambda *args: None
        sc = dict(id='a', machine='m', plan=dict(req=dict(prompt='Work')))
        s.items = [sc]
        def add(*args, **kwargs):
            self.assertEqual(args[3], 'Work')
            self.assertTrue(s._is_running(sc))
            with self.assertRaises(Error):
                s.run_now('a')
            later.items.append(dict(id='first', state='waiting'))
            raise RuntimeError('view failed after save')
        later.add.side_effect = add
        s.all = lambda: []
        s.run_now('a')
        self.assertEqual(sc['active_later'], 'first')
        self.assertFalse(s.submitting)
        self.assertTrue(s._is_running(sc))

    def test_late_schedule_result_cannot_replace_the_next_chat(self):
        s = schedules.Schedules(self.app, mock.Mock(), Error)
        s.items = [dict(id='a', active_chat=dict(sid='current'))]
        s.later = mock.Mock(lock=threading.RLock(), items=[])
        s.on_later_done(dict(id='old', schedule=dict(id='a'), state='started', machine='m', sid='old'))
        self.assertEqual(s.items[0]['active_chat']['sid'], 'current')

    def test_master_and_worker_release_only_confirmed_unstarted_tickets(self):
        jobs = master.MasterJobs(self.app, Error, None)
        jobs._save = mock.Mock()
        jobs._refresh_usage = mock.Mock()
        m = dict(machine='m', job='a', status='starting')
        w = dict(machine='m', job='b', state='starting')
        jobs.jobs['m-0123456789ab'] = dict(state='running', master=m, workers={'w': w})
        for proven in (False, True):
            self.app._call.return_value = dict(state='error', unstarted=proven)
            jobs._poll_job('m-0123456789ab', {'m': dict(online=True)})
            self.assertEqual(m['status'], 'dead' if proven else 'starting')
            self.assertEqual(w['state'], 'failed' if proven else 'starting')

    def test_stopped_worker_no_longer_asks_for_an_answer(self):
        jobs = master.MasterJobs(self.app, Error, None)
        jobs._save = mock.Mock()
        w = dict(machine='m', sid=SID, state='asked', question=dict(text='Continue?'))
        esc = dict(wid='w', answered=False)
        jobs.jobs['j'] = dict(workers={'w': w}, escalated=[esc])
        jobs._poll_worker('j', 'w', {'m': dict(online=True, sessions=[dict(sid=SID, status='stopped')])})
        self.assertTrue(esc['answered'])
        self.assertIsNone(w['question'])

    def test_failed_retry_reservation_keeps_worker_report(self):
        jobs = master.MasterJobs(self.app, Error, None)
        jobs._pins = lambda *a: ('a', 'b')
        jobs._machine_room = lambda *a: (True, None, {})
        jobs._must_queue = lambda j: False
        jobs._event = mock.Mock()
        jobs._save = mock.Mock(side_effect=[None, Error(503, 'disk full')])
        w = dict(id='w', machine='m', state='done', report='result')
        with self.assertRaises(Error):
            jobs._finish(dict(state='running'), w, dict(head='a', base_head='b'), 'failed', 'check')
        self.assertEqual(w, dict(id='w', machine='m', state='done', report='result'))
        self.app._call.assert_not_called()

    def test_todo_clear_survives_an_offline_chat_before_rpc(self):
        t = todo.Todo(self.app, None, None, Error, None)
        t.pushed['m/s'] = (['old'], 0)
        self.app._session.return_value = ({'online': False}, {})
        t.push('m/s')
        self.app.clock.return_value = todo.PUSH_AGAIN + 1
        t.where = lambda: {}
        t.spawn = lambda fn: fn()
        self.app._session.return_value = ({'online': True}, {})
        self.app.fleet.state['m'] = dict(features=[todo.HELPER])
        self.app._call.return_value = {}
        t.tick()
        self.assertEqual(self.app._call.call_args.args[1]['marks'], [])
        self.assertFalse(t.clear_pending)

    def test_stale_poll_cannot_replace_device_or_known_state_on_equal_clocks(self):
        replies = []
        def transport(*args):
            if not replies:
                replies.append(True)
                f.poll_one('m')
                return dict(ok=True, device=dict(form='server'), sessions=[])
            return dict(ok=True, device=dict(form='laptop'), sessions=[dict(sid=SID)])
        f = fleet.Fleet([dict(name='m', target='local')], transport, clock=lambda: 100)
        with mock.patch.object(f, '_keep_known') as known:
            f.poll_one('m')
            known.assert_called_once()
        self.assertEqual(f.machines['m']['form'], 'laptop')
        self.assertEqual(f.state['m']['sessions'][0]['sid'], SID)

    def test_new_poll_survives_a_clock_correction(self):
        f = fleet.Fleet([dict(name='m', target='local')], lambda *args: dict(ok=True), clock=lambda: 99)
        f.state['m']['asked'] = 100
        f.poll_one('m')
        self.assertTrue(f.state['m']['online'])

    def test_one_malformed_folder_does_not_break_board_index(self):
        c = changes.Changes(self.app, self.root, Error)
        rows = [dict(sid=SID, status='busy', cwd=['bad'], git=dict(branch='main'))]
        self.app.fleet.state['m'] = dict(sessions=rows)
        c.decorate(dict(machines=[dict(name='m', sessions=rows)]))
        self.assertEqual(rows[0]['git'], dict(branch='main'))

    def test_background_publish_does_not_reinstall_disconnected_tool(self):
        lib = library.Library(self.app, Error)
        self.app.fleet.machines = {'m': {}}
        self.app.fleet.state = {'m': dict(online=True)}
        lib.d['machines']['m'] = ['editor']
        lib.has_feature = lambda name: True
        pending = []
        lib.background = pending.append
        lib.push = mock.Mock()
        lib._push_all('editor')
        lib.d['machines']['m'].clear()
        pending.pop()()
        lib.push.assert_not_called()
        with self.assertRaises(Error):
            lib._connect_record('m', 'editor')

    def test_master_stop_retries_failed_save_and_keeps_final_usage(self):
        jobs = master.MasterJobs(self.app, Error, None)
        jid = 'm-0123456789ab'
        jobs._event = mock.Mock()
        jobs._detail = mock.Mock(return_value={})
        jobs.jobs[jid] = dict(state='running', master=dict(status='dead', machine='m', sid=SID), workers={})
        self.app.fleet.state['m'] = dict(sessions=[dict(sid=SID, tokens=42)])
        with mock.patch.object(durable, 'put', wraps=durable.put) as put:
            def write(*args, **kwargs):
                if jobs.jobs[jid]['state'] == 'stopped':
                    raise OSError('full')
            put.side_effect = write
            for _ in range(2):
                with self.assertRaises(Error):
                    jobs.stop(jid)
        jobs.stop(jid)
        self.assertEqual(json.loads(jobs.file.read_text())[jid]['usage']['master_tokens'], 42)

    def test_idle_master_poll_shares_spend_scan(self):
        jobs = master.MasterJobs(self.app, Error, None)
        for digit in '12':
            jid = 'm-' + digit * 12
            jobs.jobs[jid] = dict(state='running', master=dict(machine='m', sid=digit), workers={})
        self.app.fleet.snapshot.return_value = dict(machines=[])
        self.app.fleet.spend_view.return_value = {}
        jobs.after_poll()
        self.app.fleet.spend_view.assert_called_once()

    def test_failed_voice_job_does_not_wait_forever_on_spoken_reply(self):
        v = voice.Voice(self.app)
        owner = ('web', None, 'a' * 16, True)
        token = v.keep(owner, dict(job='j', machine='m', watch=True), 'Wait')['ticket']
        self.app.job.return_value = dict(state='error')
        result = v.turn(dict(op='board', session=owner[2], text='more words', ticket=token), 'web', None, '')
        self.assertTrue(result['keep'])
        self.assertFalse(result.get('watch'))
        self.assertNotIn(token, v.tickets)
        self.app.message.assert_not_called()

    def test_late_voice_watch_cannot_replace_new_confirmation(self):
        v = voice.Voice(self.app)
        owner = ('web', None, 'a' * 16, True)
        token = v.keep(owner, dict(job='j', machine='m', watch=True), 'Wait')['ticket']
        def finish(*args):
            v.keep(owner, dict(text='new words'), 'Send?')
            return dict(state='done', sid=SID, machine='m')
        self.app.job.side_effect = finish
        v.chats = lambda: [dict(machine='m', sid=SID, title='Work', computer='m')]
        v.label = lambda c: 'Work'
        v.identity = lambda c: SID
        v.turn(dict(op='board', session=owner[2], text='older words', ticket=token), 'web', None, '')
        self.assertEqual([item[2]['text'] for item in v.tickets.values()], ['new words'])

    def test_malformed_empty_ticket_cannot_cancel_voice_watch(self):
        v = voice.Voice(self.app)
        owner = ('web', None, 'a' * 16, True)
        token = v.keep(owner, dict(watch=True), 'Wait')['ticket']
        v.turn(dict(op='board', session=owner[2], text='go back', ticket=[]), 'web', None, '')
        self.assertIn(token, v.tickets)

    def test_failed_admission_never_returns_a_job_or_starts_delivery(self):
        a = server.App.__new__(server.App)
        a.jobs, a.jobs_lock = {}, threading.Lock()
        a.feat, a.need_jobs = mock.Mock(), mock.Mock()
        a.start_receipt = threading.local()
        a.clock = lambda: 100
        a._jobs_save = lambda: False
        with mock.patch.object(threading.Thread, 'start') as launch, self.assertRaises(Error):
            a._submit('start', 'm', dict(req=dict(prompt='keep this')), 'Work')
        launch.assert_not_called()
        self.assertFalse(a.jobs)

    def test_failed_waiting_edit_keeps_only_the_first_message(self):
        a = server.App.__new__(server.App)
        a.feat = mock.Mock()
        a.clock = lambda: 100
        a._jobs_save = lambda: False
        old = dict(req=dict(sid=SID, verb='resume', prompt='one'), wait_idle=True, said=[dict(text='one')])
        j = dict(kind='message', machine='m', plan=old, state='queued')
        a.jobs = {'j': j}
        with self.assertRaises(Error):
            a._one_job('message', 'm', dict(req=dict(sid=SID), said=[dict(text='two')]), 'More')
        self.assertEqual(j['plan'], old)
        self.assertNotIn('go', j)

    def test_review_ticket_survives_ambiguous_helper_error(self):
        jobs = master.MasterJobs(self.app, Error, None)
        jobs._save = mock.Mock()
        c = dict(machine='m', job='ticket', status='checking')
        for result, expected in [({}, 'checking'), (dict(unstarted=True), 'not checked')]:
            self.app._call.return_value = dict(state='error', **result)
            jobs._poll_check({}, {}, c, {'m': dict(online=True)})
            self.assertEqual(c['status'], expected)
            self.assertTrue(c['reason'])

    def test_remote_write_and_undo_survive_history_save_failure(self):
        s = syncfiles.SharedFiles(self.app, Error)
        fid = next(iter(syncfiles.FIXED_IDS))
        dest = dict(online=True, supported=True, label='D', error=None)
        s._resolve_plan = lambda body: (fid, 'file', 'src', ['dst'], {'dst': dest}, {}, {}, 'hello')
        sha = syncfiles._sha256('hello')
        body = dict(source_sha256=sha, expected={'dst': None})
        with mock.patch.object(syncfiles, '_atomic_write_text', side_effect=OSError('full')):
            self.assertTrue(s.apply(body, 'web')['refused'])
            self.app._call.assert_not_called()
        self.app._call.return_value = dict(id=fid, backup_id='copy', restored=True)
        self.app.fleet.snapshot.return_value = dict(machines=[dict(name='dst', online=True)])
        s._fetch_all = lambda *a, **kw: ({}, {'dst': {fid: dict(sha256=sha)}})
        for op, data, count in [(s.apply, body, 1), (s.undo, dict(id=fid), 0)]:
            with mock.patch.object(durable, 'put', side_effect=OSError('full')), self.assertRaisesRegex(Error, 'Files changed'):
                op(data, 'web')
            self.assertTrue(s.mem.dirty)
            s._need_history()
            self.assertEqual(len(json.loads(s.file.read_text())['history'][fid]), count)
        self.assertEqual(self.app._call.call_count, 2)

    def test_failed_computer_list_rollback_reports_uncertainty(self):
        a = server.App.__new__(server.App)
        a.fleet_open = lambda: True
        a.fleet = mock.Mock()
        a.fleet.reorder.side_effect = lambda names: setattr(a, '_fleet_error', OSError('full'))
        a._fleet_saved = lambda before: setattr(a, '_fleet_error', durable.Unsure("Couldn't confirm the list."))
        with self.assertRaisesRegex(Error, "Couldn't confirm"):
            a._machines_post(dict(op='order', names=[]), 'web')
        a._fleet_saved = lambda before: setattr(a, '_fleet_error', OSError('full'))  # a plain failure changed nothing
        with self.assertRaisesRegex(Error, 'nothing was changed'):
            a._machines_post(dict(op='order', names=[]), 'web')

    def test_late_bad_delta_does_not_force_another_full_list(self):
        def transport(*args):
            f.transport = lambda *a: dict(ok=True, sessions=[])
            f.poll_one('m')
            return dict(ok=True, session_changes=[999])
        f = fleet.Fleet([dict(name='m', target='local')], transport, clock=lambda: 100)
        f.poll_one('m')
        self.assertEqual(f._full_list_due['m'], 400)

    def test_failed_driver_start_removes_reservation_or_warns_of_uncertainty(self):
        a = server.App.__new__(server.App)
        a.jobs, a.jobs_lock = {}, threading.Lock()
        a.feat, a.need_jobs = mock.Mock(), mock.Mock()
        a.start_receipt = threading.local()
        a.clock = lambda: 100
        for rolled_back in (True, False):
            a._jobs_save = mock.Mock(side_effect=[True, rolled_back])
            with mock.patch.object(threading.Thread, 'start', side_effect=RuntimeError()), self.assertRaises(Error) as ex:
                a._submit('start', 'm', dict(req=dict(prompt='keep this')), 'Work')
            self.assertFalse(a.jobs)
            self.assertEqual(ex.exception.maybe_delivered, not rolled_back)
        a.feat.told_since.return_value = None
        a.jobs_mem = mock.Mock()
        a._jobs_uncertain = False
        a.jobs_mem.save.side_effect = durable.Unsure('uncertain')
        del a._jobs_save
        with self.assertRaises(Error) as ex:
            a._submit('start', 'm', dict(req=dict(prompt='keep this')), 'Work')
        self.assertTrue(ex.exception.maybe_delivered)

    def test_later_schedule_error_does_not_strand_earlier_reservation(self):
        later = mock.Mock(items=[], lock=threading.RLock())
        later.new_id.return_value = 'first'
        s = schedules.Schedules(self.app, later, Error)
        s.items = [dict(id=k, enabled=True, next_at=100, machine='m', rule=dict(kind='once', at=100),
                        plan=dict(req=dict(prompt='Work'))) for k in ('a', 'b')]
        s._budget_block = mock.Mock(side_effect=[None, RuntimeError('budget')])
        with self.assertRaises(RuntimeError):
            s.tick()
        later.add.assert_called_once()
        self.assertFalse(s.submitting)

    def test_schedule_reports_an_uncertain_queue_save(self):
        later = mock.Mock(items=[], lock=threading.RLock())
        later.new_id.return_value = 'first'
        error = Error(503, 'unknown')
        error.maybe_delivered = True
        later.add.side_effect = error
        s = schedules.Schedules(self.app, later, Error)
        s._budget_block = lambda *args: None
        s.items = [dict(id='a', machine='m', plan=dict(req=dict(prompt='')))]
        with self.assertRaises(Error):
            s.run_now('a')
        self.assertEqual(s.items[0]['history'][0]['state'], 'unclear')
        self.assertFalse(s.submitting)
