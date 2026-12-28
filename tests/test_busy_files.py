"""A file that is there and won't open is not "nothing there": no save goes over it, and what was read from an older copy
is never written on top of it (#555). Every file here is made up."""
import contextlib, io, json, os, sys, tempfile, threading, time, unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'server'))
import budget as budget_mod, durable, fleet as fleet_mod, homestate, keys as keys_mod, selfupdate, server  # noqa: E402
from tests import test_server_jobs  # noqa: E402
from tests.test_agent_safe import shut  # noqa: E402
from tests.test_rpc import NOW, SID_A, RpcBase  # noqa: E402


def read(p):
    return json.loads(Path(p).read_text(encoding='utf-8'))


@contextlib.contextmanager
def stuck(p, once=()):
    """Another program holds p: from the first try to replace it on, it can be neither replaced nor read. once: files that
    can be replaced one time only, so what was in them can't be put back."""
    real, seen, busy = os.replace, [], contextlib.ExitStack()

    def replace(a, b):
        if str(b) == str(p):
            if 'main' not in seen:
                busy.enter_context(shut(p))
            seen.append('main')
            raise PermissionError(13, 'in use')
        if str(b) in map(str, once):
            if str(b) in seen:
                raise PermissionError(13, 'in use')
            seen.append(str(b))
        return real(a, b)
    with busy, mock.patch.object(os, 'replace', replace):
        yield


class StoreBase(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.d = Path(tmp.name)
        for p in (mock.patch.dict(durable._marks, clear=True), mock.patch.object(durable, '_looked', set()), mock.patch.dict(durable._owed, clear=True),
                  mock.patch.object(durable, 'READ_RETRY', (0, 0))):
            p.start()
            self.addCleanup(p.stop)
        self.before = set(threading.enumerate())
        self.addCleanup(self.over)  # first of all: Windows doesn't delete a folder that is written to

    def over(self):
        """Waits until every thread this test started has ended, and those they started: a job is saved once more, and
        who started its chat written down, after it says done. A timer that hasn't gone off is called off."""
        end = time.monotonic() + 30
        while left := [t for t in threading.enumerate() if t not in self.before and t is not threading.current_thread()]:
            for t in left:
                if isinstance(t, threading.Timer):
                    t.cancel()
                t.join(max(0, end - time.monotonic()))
                self.assertFalse(t.is_alive(), f'still runs: {t}')

    def make(self, name, now, before=None):
        p = self.d / name
        p.write_text(json.dumps(now), encoding='utf-8')
        if before is not None:
            (self.d / (name + '.bak')).write_text(json.dumps(before), encoding='utf-8')
        return p


class PutTest(StoreBase):
    def test_force_never_writes_over_a_whole_file_that_would_not_open(self):
        for before in (None, {'v': 1}):  # nothing to go on, or an older copy
            p = self.make('a.json', {'v': 2}, before)
            with shut(p):
                d, _ = durable.load(p, {}, dict)
                for force in (True, False):
                    with self.assertRaises(durable.Broken) as e:
                        durable.put(p, json.dumps(dict(d, new=1)), force=force, keep_bak=True)
                    self.assertIn("can't be opened right now", str(e.exception))
            self.assertEqual(read(p), {'v': 2})
            with self.assertRaises(durable.Broken):  # it opens again, but what the caller holds is still the older one
                durable.put(p, json.dumps(dict(d, new=1)), force=True)
            d, _ = durable.load(p, {}, dict)
            durable.put(p, json.dumps(dict(d, new=1)), force=True)
            self.assertEqual(read(p), {'v': 2, 'new': 1})

    def test_a_file_that_was_put_aside_or_is_gone_can_be_saved(self):
        p = self.d / 'a.json'
        p.write_bytes(b'')
        durable.load(p, {}, dict)
        durable.put(p, '{"v": 3}', force=True)
        self.assertEqual(read(p), {'v': 3})
        with shut(p):
            durable.load(p, {}, dict)
        p.unlink()
        with self.assertRaises(durable.Broken):  # what was read while it was there is not what it held
            durable.put(p, '{"v": 4}', force=True)
        durable.put(p, '{"v": 4}', force=True)
        self.assertEqual(read(p), {'v': 4})

    def test_what_was_taken_out_is_in_no_copy_after_a_kill(self):
        class Killed(BaseException):
            pass
        p, bak, real = self.d / 'devices.json', self.d / 'devices.json.bak', os.replace

        def dies_at(n):
            left = [n]

            def replace(*a):
                real(*a)
                left[0] -= 1
                if not left[0]:
                    raise Killed
            return mock.patch.object(os, 'replace', replace)
        self.make('devices.json', {'token-one': {}}, {'token-one': {}})
        with dies_at(1), self.assertRaises(Killed):
            durable.put(p, '{}', fresh=True)
        self.assertEqual((read(p), read(bak)), ({'token-one': {}}, {}), 'the copy first: nothing was changed yet')
        with dies_at(2), self.assertRaises(Killed):
            durable.put(p, '{}', fresh=True)
        self.assertEqual((read(p), read(bak)), ({}, {}))
        self.make('devices.json', {'token-one': {}})

        def held(a, b):  # by another program, so nothing takes its place
            if str(b) == str(p):
                raise PermissionError(13, 'in use')
            return real(a, b)
        with mock.patch.object(os, 'replace', held), self.assertRaises(OSError):
            durable.put(p, '{}', fresh=True)
        self.assertEqual(read(bak), read(p), 'nothing changed, and there is a copy')

    def test_a_refused_save_leaves_the_copy_as_it_was(self):
        p, bak = self.d / 'devices.json', self.d / 'devices.json.bak'
        for before in ({'one': {}, 'two': {}}, None):
            self.make('devices.json', {'one': {}, 'two': {}}, before)
            if os.name != 'nt' and before:
                bak.chmod(0o600)
            with stuck(p), self.assertRaises(OSError) as e:
                durable.put(p, '{"one": {}}', fresh=True)
            self.assertNotIsInstance(e.exception, durable.Unsure)
            self.assertEqual(read(bak) if bak.exists() else None, before)
            if os.name != 'nt' and before:
                self.assertEqual(bak.stat().st_mode & 0o777, 0o600)
            self.assertEqual(sorted(f.name for f in self.d.iterdir()), ['devices.json'] + ['devices.json.bak'] * bool(before))
            bak.unlink(missing_ok=True)

    def test_a_copy_that_could_not_be_put_back_is_said_and_put_back_later(self):
        p, bak, both = self.d / 'devices.json', self.d / 'devices.json.bak', {'one': {}, 'two': {}}
        self.make('devices.json', both, both)
        with stuck(p, once=[bak]), self.assertRaises(durable.Unsure) as e:
            durable.put(p, '{"one": {}}', fresh=True)
        self.assertNotIn('nothing', str(e.exception))
        with stuck(p), self.assertRaises(OSError) as e:  # the next try has not forgotten what was there
            durable.put(p, '{"one": {}}', fresh=True)
        self.assertNotIsInstance(e.exception, durable.Unsure)
        self.assertEqual(read(bak), both)
        durable.put(p, '{"one": {}}', fresh=True)
        self.assertEqual((read(p), read(bak), durable._owed), ({'one': {}}, {'one': {}}, {}))

    def test_a_copy_that_will_not_open_is_left_until_the_file_is_saved(self):
        both = {'one': {}, 'two': {}}
        p, bak = self.make('devices.json', both, both), self.d / 'devices.json.bak'
        with shut(bak), stuck(p), self.assertRaises(OSError):
            durable.put(p, '{"one": {}}', fresh=True)
        self.assertEqual(read(bak), both)
        with shut(bak):
            durable.put(p, '{"one": {}}', fresh=True)
        self.assertEqual((read(p), bak.exists()), ({'one': {}}, False), 'what was taken out is in neither')

    def test_locked_stale_backup_blocks_removal_before_the_main_write(self):
        both = {'one': {}, 'two': {}}
        p, bak = self.make('devices.json', both, both), self.d / 'devices.json.bak'
        swap, unlink = os.replace, os.unlink

        def locked(src, dst):
            if bak in (src, dst):
                raise PermissionError
            swap(src, dst)

        def held(path):
            if path == bak:
                raise PermissionError
            unlink(path)

        with mock.patch.object(os, 'replace', locked), mock.patch.object(os, 'unlink', held):
            with self.assertRaises(OSError):
                durable.put(p, '{"one": {}}', fresh=True)
        self.assertEqual((read(p), read(bak)), (both, both))
        durable.put(p, '{"one": {}}', fresh=True)
        p.write_bytes(b'')
        self.assertEqual(durable.load(p, {}), ({'one': {}}, durable.RECOVERED))

    def test_failed_fresh_copy_never_retires_the_only_good_file(self):
        before = {'one': {}, 'two': {}}
        p, bak = self.make('devices.json', {}, before), self.d / 'devices.json.bak'
        p.unlink()
        with shut(bak), self.assertRaises(OSError):
            durable.put(p, '{"one": {}}', fresh=True)
        self.assertEqual(read(bak), before)

    def test_a_memory_says_when_it_is_not_sure(self):
        p, held = self.make('m.json', {'v': 1}, {'v': 1}), {}

        def take(d, status):
            held.clear()
            held.update(d or {})
        m = durable.Memory(p, take)
        m.open()
        for once, unsure in (((), False), ([self.d / 'm.json.bak'], True)):
            with stuck(p, once), self.assertRaises(durable.Broken) as e, m.change(lambda: held, fresh=True):
                held['v'] = 2
            self.assertEqual((held, isinstance(e.exception, durable.Unsure), m.dirty), ({'v': 1}, unsure, unsure))
            self.assertEqual('nothing was changed' in str(e.exception), not unsure)

    def test_the_mode_of_the_keys_is_not_changed_by_a_refused_save(self):
        p = self.make('server.json', {'keys': 'off'}, {'keys': 'off'})
        with stuck(p):
            with self.assertRaises(OSError):
                keys_mod.set_mode(p, 'only')
            self.assertEqual(durable.load(p, {}, dict)[0], {'keys': 'off'})

    def test_copy_survives_two_failed_restores(self):
        p = self.make('a.json', {}, {'saved': 1})
        p.write_bytes(b'')
        with mock.patch.object(durable, 'put', side_effect=OSError):
            for _ in range(2):
                self.assertEqual(durable.load(p, {}), ({'saved': 1}, durable.RECOVERED))
        self.assertEqual(durable.load(p, {})[0], {'saved': 1})
        self.assertEqual(read(p), {'saved': 1})

    def test_deeply_nested_store_uses_good_copy(self):
        p = self.make('a.json', {}, {'saved': 1})
        p.write_bytes(b'{"oops":' + b'[' * 10000 + b']' * 10000 + b'}')
        self.assertEqual(durable.load(p, {}), ({'saved': 1}, durable.RECOVERED))

    def test_a_kill_never_takes_the_last_good_copy(self):
        """The file is damaged and was put aside, so its copy is all there is."""
        p, bak = self.make('devices.json', {}, {'one': {}, 'two': {}}), self.d / 'devices.json.bak'
        p.write_bytes(b'')
        with mock.patch.object(durable, 'put', side_effect=OSError):  # (so the file is not made again from the copy)
            self.assertEqual(durable.load(p, {}, dict)[0], {'one': {}, 'two': {}})
        self.assertFalse(p.exists())
        real, seen = os.unlink, []

        def unlink(q, *a, **k):
            if str(q) == str(bak):
                seen.append(p.exists())
            return real(q, *a, **k)
        with mock.patch.object(os, 'unlink', unlink):
            durable.put(p, '{"one": {}}', fresh=True, force=True)
        self.assertNotIn(False, seen, 'the copy never goes before the file is there')
        self.assertEqual((read(p), read(bak)), ({'one': {}}, {'one': {}}))

    def test_a_damaged_file_waits_for_a_copy_that_will_not_open(self):
        p = self.make('a.json', {}, {'v': 1})
        p.write_bytes(b'{"v": ')
        with shut(self.d / 'a.json.bak'):
            self.assertEqual(durable.load(p, {}, dict), ({}, durable.BROKEN))
            with self.assertRaises(durable.Broken):
                durable.put(p, '{"v": 9}', force=True)
        self.assertEqual(p.read_bytes(), b'{"v": ')
        self.assertEqual(durable.load(p, {}, dict), ({'v': 1}, durable.RECOVERED))

    def test_nobody_waits_behind_a_copy_that_will_not_open(self):
        p, slept = self.make('a.json', {}, {'v': 1}), []
        p.write_bytes(b'')

        def sleep(s):
            slept.append(durable._lock._is_owned())
        with shut(self.d / 'a.json.bak'), mock.patch.object(durable.time, 'sleep', sleep):
            for _ in range(3):
                self.assertEqual(durable.load(p, {}, dict), ({}, durable.BROKEN))
        self.assertEqual(slept, [False, False], 'the first time only, and never while it holds the lock')

    def test_a_read_that_works_elsewhere_does_not_clear_this_one(self):
        """One thread got the older copy. Another opened the file meanwhile, and that says nothing about the first one's."""
        p = self.make('prefs.json', {'v': 2, 'more': 1}, {'v': 1})
        with shut(p):
            d, _ = durable.load(p, {}, dict)
        t = threading.Thread(target=durable.load, args=(p, {}, dict))
        t.start()
        t.join()
        with self.assertRaises(durable.Broken):
            durable.put(p, json.dumps(dict(d, new=1)), force=True)
        self.assertEqual(read(p), {'v': 2, 'more': 1})


class MemoryTest(StoreBase):
    """The one rule for a store that is kept in memory."""

    def store(self, p, **kw):
        self.held = None

        def take(d, status):
            self.held = d or {}
        return durable.Memory(p, take, **kw)

    def test_once_it_opens_the_file_is_the_store(self):
        p = self.make('a.json', {'mine': {'n': 2}}, {'mine': {'n': 1}, 'gone': {'n': 1}})
        mem = self.store(p)
        with shut(p):
            self.assertFalse(mem.open())
            self.assertEqual(self.held, {'mine': {'n': 1}, 'gone': {'n': 1}}, 'the older copy, to read')
            for _ in range(2):  # the second try is no better than the first
                with self.assertRaises(durable.Broken), mem.change(lambda: self.held):
                    self.held['new'] = {}
                self.assertNotIn('new', self.held)
        self.assertTrue(mem.open())
        self.assertEqual(self.held, {'mine': {'n': 2}})
        with mem.change(lambda: self.held):
            self.held['new'] = {}
        self.assertEqual(read(p), {'mine': {'n': 2}, 'new': {}})

    def test_a_change_that_cannot_be_saved_is_taken_back_and_said(self):
        p = self.make('a.json', {'v': 1})
        mem = self.store(p)
        mem.open()
        with mock.patch.object(os, 'replace', side_effect=PermissionError(13, 'in use')):
            with self.assertRaises(durable.Broken) as e, mem.change(lambda: self.held):
                self.held['v'] = 2
        self.assertIn('nothing was changed. Try again in a moment.', str(e.exception))
        self.assertEqual((self.held, read(p)), ({'v': 1}, {'v': 1}))

    def test_what_it_noted_itself_is_saved_at_the_next_chance(self):
        p = self.make('a.json', {'v': 1})
        mem = self.store(p)
        mem.open()
        self.held['v'] = 2
        with mock.patch.object(os, 'replace', side_effect=PermissionError(13, 'in use')), self.assertRaises(OSError):
            mem.save(self.held)
        self.assertTrue(mem.dirty)
        with shut(p):  # someone else's look at the file changes nothing: the memory is the truth
            durable.load(p, {}, dict)
        mem.save(self.held)
        self.assertEqual((read(p), mem.dirty), ({'v': 2}, False))


class ServerStoresTest(StoreBase):
    def test_the_week_is_kept_across_a_busy_start(self):
        now = 1_800_000_000.0
        reset, hour = now + 3 * 86400, 3600
        p = self.make('week_history.json', {'account': 'default', 'reset': reset, 'samples': [[now - 2 * hour, 5.0], [now - hour, 6.0]], 'cut': None})
        a = self.make('week_archive.json', {'account': 'default', 'weeks': [{'reset': reset - 7 * 86400, 'pct': 40, 'days': []}]})
        with shut(p, a), contextlib.redirect_stdout(io.StringIO()):
            h = fleet_mod.WeekHistory(p)
            h.record(7.0, reset, now)  # dropped: the next poll says it again
        self.assertEqual(len(read(p)['samples']), 2)
        h.record(8.0, reset, now + hour)
        self.assertEqual([s[1] for s in read(p)['samples']], [5.0, 6.0, 8.0])
        self.assertEqual([w['pct'] for w in h.weeks], [40])

    def test_keys_are_not_set_from_an_older_copy(self):
        p = self.make('server.json', {'bind': ['127.0.0.1'], 'keys': 'both'}, {'keys': 'off'})
        with shut(p):
            with self.assertRaises(RuntimeError):
                keys_mod.set_mode(p, 'only')
        self.assertEqual(read(p), {'bind': ['127.0.0.1'], 'keys': 'both'})

    def test_the_hard_limit_holds_while_its_note_cannot_be_written(self):
        p = self.make('budget_state.json', {'hard_day': '2026-01-01'})
        app = mock.Mock(state_dir=self.d, clock=lambda: 1_800_000_000.0)
        b = budget_mod.Budget(app, self.d, Exception)
        st = {'blocking': True, 'day': '2027-01-15', 'hard_reason': 'today', 'today': 99, 'five_hour': 1}
        with shut(p), mock.patch.object(b, 'status', lambda now: st), mock.patch.object(b, 'stop_all', return_value=([], [])) as stop:
            b._check()
            b._check()
        self.assertEqual(stop.call_count, 1, 'once a day, as always')
        self.assertEqual(read(p), {'hard_day': '2026-01-01'})

    def test_a_home_that_arrives_never_forgets_this_computers_addresses(self):
        staged, here = self.make('staged.json', {'bind': ['192.0.2.9'], 'keys': 'both'}), self.make('server.json', {'bind': ['127.0.0.1']})
        with shut(here), mock.patch.object(homestate.time, 'sleep'):
            with self.assertRaises(homestate.Refused):
                homestate._addresses(staged, here)
        homestate._addresses(staged, here)
        self.assertEqual(read(staged), {'keys': 'both', 'bind': ['127.0.0.1']})
        here.write_bytes(b'{"bind": ["127')  # damaged: that is when a home is brought back
        bak = self.make('server.json.bak', {'bind': ['127.0.0.2']})
        with shut(bak), mock.patch.object(homestate.time, 'sleep'), self.assertRaises(homestate.Refused):
            homestate._addresses(staged, here)
        homestate._addresses(staged, here)
        self.assertEqual(read(staged), {'keys': 'both', 'bind': ['127.0.0.2']})
        bak.unlink()
        homestate._addresses(staged, here)
        self.assertEqual(read(staged), {'keys': 'both'}, 'no good copy: worked out at the next start')
        here.unlink()
        homestate._addresses(staged, here)
        self.assertEqual(read(staged), {'keys': 'both'}, 'none here: worked out at the next start')

    def test_an_update_keeps_what_its_state_said(self):
        p = self.make('state.json', {'from': '1.0', 'step': 'starting'})
        with shut(p):
            st = selfupdate.State(self.d)
            st.put(step='downloading')
        self.assertEqual(read(p)['step'], 'starting')
        st.put(got=1)
        self.assertEqual({k: read(p)[k] for k in ('from', 'step', 'got')}, {'from': '1.0', 'step': 'downloading', 'got': 1})


class AppStoresTest(StoreBase):
    """What the server keeps in memory: it started while its files would not open, and saves once they do."""
    SID = test_server_jobs.SID

    def start(self, baks=None, inside=None, **files):
        """The app, started while these files were shut. inside(app) runs while they are. They open again when this returns."""
        ps = [self.make(n + '.json', d, (baks or {}).get(n)) for n, d in files.items()]
        with contextlib.redirect_stdout(io.StringIO()):
            with shut(*ps):
                fl = fleet_mod.Fleet([{'name': 'desk', 'label': 'Desk', 'target': 'me@x', 'os': 'mac'},
                                      {'name': 'attic', 'label': 'Attic', 'target': 'me@y', 'os': 'mac'}], test_server_jobs.Machine())
                if 'fleet' in files:  # (as main does)
                    fleet_mod.FleetConfig(self.d / 'fleet.json').load()
                app = server.App(fl, state_dir=self.d, web_dir=self.d, cfg_dir=self.d, sleep=lambda s: None, poll_every=0, retry_waits=(0, 0))
                app._refresh_soon = lambda *a, **k: None
                app.clock = lambda: NOW
                if inside:
                    inside(app)
        return app

    def refused(self, fn, *a, **k):
        """fn says no in plain words, twice: a second try is no better than the first (503 to an app)."""
        for _ in range(2):
            with contextlib.redirect_stdout(io.StringIO()), self.assertRaises((server.HttpError, durable.Broken)) as e:
                fn(*a, **k)
            self.assertEqual(getattr(e.exception, 'code', 503), 503, e.exception)
            self.assertRegex(str(e.exception), 'ry again in a moment|Wait a moment and try again')

    def test_the_persons_mark_stands_over_a_guess(self):
        def meanwhile(app):
            app.feat.started.put('attic/s1', 'claude', 'seen', 'sdk')
            self.refused(app.feat.started.mark, 'attic/s1', 'claude')
        app = self.start(started={'attic/s1': {'by': 'you', 'src': 'mark', 'at': NOW}}, inside=meanwhile)
        self.assertFalse(app.feat.started.put('attic/s1', 'claude', 'seen', 'sdk'))
        app.feat.started.put('desk/s9', 'claude', 'seen', 'sdk')
        d = read(self.d / 'started.json')
        self.assertEqual((d['attic/s1']['src'], sorted(d)), ('mark', ['attic/s1', 'desk/s9']))

    def test_a_chat_the_person_took_over_stays_theirs(self):
        task = {'state': 'done', 'created': NOW, 'machine': 'attic', 'sid': 's1', 'from': {'machine': 'desk', 'sid': 's0'}}
        app = self.start(origins={'attic/s1': {'mine': True, 'at': NOW}}, inside=lambda app: app.feat.dispatch.ready())
        self.assertTrue(app.feat.dispatch.ready())
        self.assertEqual(read(self.d / 'origins.json'), {'attic/s1': {'mine': True, 'at': NOW}})
        for p in self.d.iterdir():
            if p.is_file():
                p.unlink()
        durable._marks.clear()
        self.make('dispatch.json', {'t1': task})
        app = self.start(origins={'attic/s1': {'mine': True, 'at': NOW}}, inside=lambda app: app.feat.dispatch.ready())
        self.assertTrue(app.feat.dispatch.ready())
        self.assertTrue(app.feat.dispatch.o['attic/s1'].get('mine'), 'the file, not what was made from the tasks')

    def test_a_finished_task_does_not_go_back_to_its_start(self):
        done = {'state': 'done', 'created': NOW, 'machine': 'attic', 'sid': 's1'}
        app = self.start(baks={'dispatch': {'t1': {'state': 'starting', 'created': NOW, 'machine': 'attic'}}}, dispatch={'t1': done},
                         inside=lambda app: self.refused(app.feat.dispatch.start, {'from': {'machine': 'desk'}, 'task': 'x'}))
        self.assertTrue(app.feat.dispatch.ready())
        self.assertEqual({k: app.feat.dispatch.d['t1'].get(k) for k in done}, done)

    def test_a_chat_that_was_handed_back_stays_so(self):
        k, row = 'attic/' + self.SID, {'mine': True, 'at': NOW}
        app = self.start(baks={'origins': {k: row}}, origins={k: row},
                         inside=lambda app: self.refused(app.feat.dispatch.adopt, k, on=False))
        with contextlib.redirect_stdout(io.StringIO()):
            app.feat.dispatch.adopt(k, on=False)
        self.assertNotIn('mine', app.feat.dispatch.o.get(k) or {})
        app.feat.dispatch.o['desk/s9'] = {'at': NOW}
        app.feat.dispatch._save_origins()
        self.assertNotIn('mine', read(self.d / 'origins.json').get(k) or {})

    def test_a_job_list_that_opens_late_goes_on(self):
        jid, was = 's-aaaaaaaaaaaa', {'kind': 'resume', 'machine': 'attic', 'sid': self.SID, 'plan': {}, 'created': NOW - 9}
        app = self.start(jobs={jid: dict(was, state='sending', step='sending', out=NOW - 9)},
                         inside=lambda app: self.refused(app._submit, 'resume', 'attic', {}, 'x'))
        self.assertEqual(app.jobs, {})
        with contextlib.redirect_stdout(io.StringIO()):
            self.assertTrue(app.jobs_open())
        j = app.jobs[jid]
        self.assertEqual((j['state'], bool(j['error'])), ('error', True), 'ended and said, as after any restart')
        self.assertEqual(read(self.d / 'jobs.json')[jid]['state'], 'error')

    def test_the_computers_are_read_again_without_a_restart(self):
        rows = [{'name': 'desk', 'label': 'Desk', 'target': 'me@x', 'os': 'mac'}, {'name': 'attic', 'label': 'Attic', 'target': 'me@y', 'os': 'mac'},
                {'name': 'barn', 'label': 'Barn', 'target': 'me@z', 'os': 'linux'}]
        ask = {'op': 'rename', 'machine': 'desk', 'label': 'New'}
        app = self.start(fleet={'machines': rows}, inside=lambda app: self.refused(app.machines_post, ask))
        self.assertEqual([m['label'] for m in read(self.d / 'fleet.json')['machines']], ['Desk', 'Attic', 'Barn'])
        real = os.replace

        def held(a, b):
            if str(b).endswith('fleet.json'):
                raise PermissionError(13, 'in use')
            return real(a, b)
        with mock.patch.object(os, 'replace', held):  # it opens, but nothing takes its place
            self.refused(app.machines_post, ask)
            self.assertEqual(app.fleet.machines['desk']['label'], 'Desk')
        p, bak, gone = self.d / 'fleet.json', self.d / 'fleet.json.bak', {'op': 'remove', 'machine': 'barn'}
        with stuck(p):  # nor can it be read, also not after a restart
            self.refused(app.machines_post, gone)
            self.assertIn('barn', app.fleet.machines)
            self.assertEqual([m['name'] for m in fleet_mod.FleetConfig(p).load()], ['desk', 'attic', 'barn'])
        durable.load(p, {}, dict)
        with stuck(p, once=[bak]), self.assertRaises(server.HttpError) as e:
            app.machines_post(gone)
        self.assertEqual(e.exception.code, 503)
        self.assertIn('may be there or not', str(e.exception))
        self.assertIn('barn', app.fleet.machines)
        app.machines_post(ask)
        self.assertEqual([m['label'] for m in read(p)['machines']], ['New', 'Attic', 'Barn'])
        self.assertEqual(read(bak), read(p))

    def test_the_library_refuses_a_change_and_keeps_every_tool(self):
        def tool(n):
            return {'latest': 1, 'versions': [], 'description': n}

        def meanwhile(app):
            lib = app.feat.library
            self.refused(lib.post, '/api/library/defaults', {'tool': 'one', 'on': True})
            self.refused(lib.known, 'two')  # not "there is no such tool"
            self.assertTrue(lib.broken, 'no computer drops a tool')
            lib.job_done({'kind': 'start', 'state': 'done', 'machine': 'attic', 'sid': self.SID, 'tools': ['two'], 'plan': {'tools': ['two']}})
        app = self.start(baks={'library': {'tools': {'one': tool('one')}}}, library={'tools': {'one': tool('one'), 'two': tool('two')}}, inside=meanwhile)
        lib, p = app.feat.library, self.d / 'library.json'
        lib.background = lambda fn: None
        self.assertEqual(lib.known('two'), 'two')
        self.assertFalse(lib.broken)
        self.assertEqual(lib.d['chats'], {'attic/' + self.SID: ['two']}, 'what a job said waited')
        with mock.patch.object(os, 'replace', side_effect=PermissionError(13, 'in use')):
            self.refused(lib.defaults, {'tool': 'one', 'on': True})
            self.refused(lib.delete, {'tool': 'two'})
        self.assertEqual((lib.d['defaults'], sorted(lib.d['tools'])), ([], ['one', 'two']))
        lib.defaults({'tool': 'one', 'on': True})
        self.assertEqual((sorted(read(p)['tools']), read(p)['defaults']), (['one', 'two'], ['one']))

    def test_a_chat_started_meanwhile_loses_no_tool(self):
        def tool(n):
            return {'latest': 1, 'versions': [], 'description': n, 'auto': True}
        kept, k = {'attic/' + self.SID: ['one', 'two']}, {}
        full = {'tools': {'one': tool('one'), 'two': tool('two')}, 'defaults': ['one', 'two'], 'chats': kept}
        older = {'tools': {'one': tool('one')}, 'defaults': ['one'], 'chats': {'attic/' + self.SID: ['one']}}
        start = {'verb': 'start', 'folder': 'x', 'prompt': 'hello'}

        def meanwhile(app):
            app.fleet.state['attic'].update(online=True, features=['library'])
            lib, calls = app.feat.library, app.fleet.transport.calls
            for kind, req, tools in (('resume', {'verb': 'resume', 'sid': self.SID}, None), ('start', start, ['one'])):
                jid = app._submit(kind, 'attic', {'req': req}, 'x')['job']
                self.over()
                self.assertEqual(app.jobs[jid]['state'], 'done', app.jobs[jid])
                # a chat that goes on keeps its own list; a new one gets what is known
                self.assertEqual(next(c for c in calls if c['verb'] == kind).get('tools'), tools)
            k['late'] = lib.plan_tools('start', 'attic', {'req': start})  # this one's file opens in time
        app = self.start(baks={'library': older}, library=full, inside=meanwhile)
        lib = app.feat.library
        self.assertEqual(lib.ready('attic', k['late'], start)['tools'], ['one', 'two'])
        self.assertNotIn('tools_wait', k['late'])
        self.assertEqual(lib.d['chats'], kept, 'no list from the older copy is written down')
        self.assertEqual(read(self.d / 'library.json')['chats'], kept)

    def test_a_finished_job_is_remembered_until_its_task_can_hear_of_it(self):
        jid, now = 's-aaaaaaaaaaaa', [NOW]
        over = {'kind': 'start', 'machine': 'attic', 'plan': {}, 'state': 'done', 'created': NOW, 'finished': NOW}

        def meanwhile(app):
            app.clock = lambda: now[0]
            app.jobs[jid] = over
            now[0] += 2 * server.JOB_KEEP
            app._jobs_save()
            self.assertIn(jid, app.jobs)
        app = self.start(dispatch={}, inside=meanwhile)
        self.assertTrue(app.feat.dispatch.ready())
        app._jobs_save()
        self.assertIn(jid, app.jobs, 'the next look at the tasks finds it')
        now[0] += server.JOB_KEEP + 1
        app._jobs_save()
        self.assertNotIn(jid, app.jobs)

    def test_only_what_was_starting_before_is_settled(self):
        def row(n, state):
            return {'id': n, 'state': state, 'machine': 'attic', 'plan': {'req': {}}, 'when': {'kind': 'on'}, 'created': NOW}
        app = self.start(jobs={}, later={'items': [row('l-1', 'starting'), row('l-2', 'waiting')]})
        later, told = app.feat.later, []
        with later.lock:
            later.mem.open()
        next(x for x in later.items if x['id'] == 'l-2')['state'] = 'starting'  # another thread sends it now
        with mock.patch.object(later, 'finished', lambda jid, j: told.append(jid)), contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(len(later.owed), 1)
            app.jobs_open()
            later.recover()
        self.assertEqual(len(told), 1)

    def test_a_lost_library_stays_lost_when_a_change_is_taken_back(self):
        (self.d / 'library.json').write_bytes(b'')
        lib = self.start().feat.library
        self.assertTrue(lib.broken)
        with mock.patch.object(os, 'replace', side_effect=PermissionError(13, 'in use')), self.assertRaises(durable.Broken), lib._change():
            lib.d['defaults'] = []
        self.assertTrue(lib.broken, 'so no computer drops its tools')

    def test_what_the_server_notes_is_added_to_what_the_file_holds(self):
        chat = {'title': 'Old', 'ended': NOW, 'machine': 'attic', 'sid': 's1'}

        def note(app):
            f = app.feat
            f.threads._dirty = True
            f.threads.observe([])
            f.auto.fetch('desk')
            with mock.patch.object(app, '_call', return_value={'ok': True, 'all': {'n': 1}, 'rows': [{'sid': 'n', 'mtime': 1}]}):
                f.browse.refresh('desk')
            f.projects.fetch('desk')
            f.library.refresh('desk')
            f.changes.clock = app.clock
            f.changes._learn('desk', {'checkout': 'b' * 12, 'branch': 'fix', 'pr': {'number': 2, 'url': 'https://github.com/acme/site/pull/2'}})
        files = dict(chats={'attic/s1': chat, 'attic/own': dict(chat, own_codex=True)}, caps={'attic': {'at': NOW, 'caps': {}}},
                     browse_index={'attic': {'rows': {'s1': {'sid': 's1'}, 's2': {'sid': 's2', 'agent': 'codex', 'own': True}}, 'since': 1}},
                     projects_seen={'attic': {'at': NOW, 'folders': []}}, pull_requests={'attic/' + 'a' * 12: {'pr': {'number': 1}, 'at': NOW}},
                     library_state={'attic': {'at': NOW}})
        app = self.start(inside=note, **files)
        for name, d in files.items():
            self.assertEqual(read(self.d / (name + '.json')), d, name)
        with contextlib.redirect_stdout(io.StringIO()):
            note(app)
        for name, old, new in (('chats', 'attic/s1', None), ('caps', 'attic', 'desk'), ('browse_index', 'attic', 'desk'),
                               ('projects_seen', 'attic', 'desk'), ('library_state', 'attic', 'desk'),
                               ('pull_requests', 'attic/' + 'a' * 12, 'desk/' + 'b' * 12)):
            with self.subTest(name):
                d = read(self.d / (name + '.json'))
                self.assertIn(old, d)
                if new:
                    self.assertIn(new, d)
        self.assertNotIn('attic/own', read(self.d / 'chats.json'), 'what was turned off does not come back this way')

    def test_alerts_need_no_restart(self):
        rows = {'asked': {'attic/s1': {'at': NOW}}, 'open': {}}

        def meanwhile(app):
            self.assertIsNotNone(app.alerts.check(), 'it looks again soon')
            self.assertNotIn('alerts', app.sessions())
        app = self.start(alerts={'asked': {}, 'open': {}}, inside=meanwhile)
        self.make('alerts.json', rows)
        with app.alerts.lock:
            self.assertTrue(app.alerts.mem.open())
        self.assertEqual(sorted(app.alerts.asked), ['attic/s1'])

    def test_what_a_computer_that_is_off_said_is_kept(self):
        known = {'features': ['browse'], 'versions': None, 'models': None, 'accounts': []}
        p = self.make('known.json', {'attic': known})
        app, answer = self.start(), test_server_jobs.Machine()

        def off(target, req, timeout):
            if target == 'me@y':
                raise OSError('off')
            return answer(target, req, timeout)
        app.fleet.transport = off
        with contextlib.redirect_stdout(io.StringIO()):
            with shut(p):
                app.fleet.keep_known(p)
                app.fleet.poll_one('desk')
            self.assertEqual(list(read(p)), ['attic'])
            app.fleet.poll()
        self.assertEqual(sorted(read(p)), ['attic', 'desk'])
        self.assertEqual(read(p)['attic']['features'], ['browse'])

    def test_what_a_computer_that_is_off_used_is_kept(self):
        row = {'since': 5.0, 'at': 6.0, 'total': 9, 'n': 0, 'chats': []}
        p = self.make('spend.json', {'attic': row})
        fl = self.start().fleet

        def got():
            fl._spend_asked['desk'] = {'week': 5.0, 'at': 6.0}
            fl._spend_got('desk', {'total': 3, 'n': 0, 'chats': []}, 7.0)
        with shut(p), contextlib.redirect_stdout(io.StringIO()):
            fl.keep_spend(p)
            got()
        self.assertNotIn('desk', fl._spend_asked, 'it is asked again')
        got()
        self.assertEqual({k: v['total'] for k, v in read(p).items()}, {'attic': 9, 'desk': 3})

    def test_a_refused_save_is_told_in_plain_words(self):
        app = self.start(names={'attic/s1': 'Mine'})
        with shut(self.d / 'names.json'), contextlib.redirect_stdout(io.StringIO()):
            durable.load(self.d / 'names.json', {}, dict)
            with self.assertRaises(durable.Broken) as e:
                app._save_json('names.json', {'desk/s9': 'New'}, force=True)
        self.assertEqual(str(e.exception), "names.json is there but can't be opened right now, so nothing was saved. Try again in a moment.")
        self.assertEqual(read(self.d / 'names.json'), {'attic/s1': 'Mine'})


OURS = {'type': 'command', 'command': 'python3 ~/.claude/switchboard/sb.py statusline'}
THEIRS = {'type': 'command', 'command': 'my-line'}


class HelperBase(RpcBase):
    def setUp(self):
        super().setUp()
        self.c = self.tmp / 'claude'
        (self.c / 'switchboard').mkdir(parents=True)
        self.state = self.sb.paths()['state']
        self.state.mkdir(parents=True, exist_ok=True)

    def put(self, p, obj):
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(json.dumps(obj), encoding='utf-8')
        return p

    def limits(self, ago):
        return dict({k: None for k in self.sb.LIMIT_KEYS}, updated=NOW - ago)


class HelperTest(HelperBase):
    def test_uninstall_keeps_the_old_status_line_until_it_is_back(self):
        sp, prev = self.put(self.c / 'settings.json', {'statusLine': OURS}), self.put(self.c / 'switchboard' / 'statusline.prev.json', THEIRS)
        self.put(self.c / 'switchboard' / 'setup.json', {'added': {}})
        self.assertTrue(self.sb._sb_statusline(OURS))
        with shut(prev), self.assertRaises(OSError):  # uninstall names the folder and ends with 1
            self.sb.uninstall_folder(self.c)
        self.assertEqual((read(prev), read(sp)), (THEIRS, {'statusLine': OURS}))
        self.sb.uninstall_folder(self.c)
        self.assertEqual(read(sp)['statusLine'], THEIRS)
        self.assertFalse(prev.exists())

    def test_uninstall_leaves_a_damaged_copy_of_the_status_line(self):
        sp, prev = self.put(self.c / 'settings.json', {'statusLine': OURS}), self.c / 'switchboard' / 'statusline.prev.json'
        prev.write_bytes(b'{"type": "comm')
        self.put(self.c / 'switchboard' / 'setup.json', {'added': {}})
        self.sb.uninstall_folder(self.c)
        self.assertNotIn('statusLine', read(sp))
        self.assertEqual(prev.read_bytes(), b'{"type": "comm')

    def test_a_persons_own_codex_hooks_stay(self):
        self.assertFalse(self.sb._is_sb_codex_hook('python3 my-sb.py codex-hook'))
        self.assertFalse(self.sb._is_sb_codex_hook('python3 sb.py codex-hook --extra'))
        self.assertTrue(self.sb._is_sb_codex_hook('python3 "/bin/sb.py" codex-hook'))
        home = self.tmp / 'codex'
        mine = {'hooks': {'Stop': [{'hooks': [{'type': 'command', 'command': 'my-hook'}]}]}}
        old = self.sb.codex_hooks_doc(mine, 'python3 sb.py codex-hook')
        old['hooks']['Stop'].append({'hooks': [{'command': 'last'}]})
        new = self.sb.codex_hooks_doc(old, 'python sb.py codex-hook')
        self.assertEqual([g['hooks'][0]['command'] for g in new['hooks']['Stop']],
                         ['my-hook', 'python sb.py codex-hook', 'last'])
        p = self.put(home / 'hooks.json', mine)
        with shut(p), self.assertRaises(OSError):
            self.sb.codex_write_hooks(home, 'python3 sb.py codex-hook')
        self.assertEqual(read(p), mine)
        p.write_bytes(b'{"hooks": ')
        with self.assertRaises(ValueError):
            self.sb.codex_write_hooks(home, 'python3 sb.py codex-hook')
        self.assertEqual(p.read_bytes(), b'{"hooks": ')

    def test_our_compact_window_stays_ours_and_theirs_theirs(self):
        key, on = self.sb.COMPACT_KEY, {'setup_compact_window': True}
        sp, rec = self.put(self.c / 'settings.json', {}), self.c / 'switchboard' / 'setup.json'
        self.sb.apply_setup(self.c, on, compact='400000')
        was = read(rec)
        with shut(rec):
            for opts in (on, {}):
                with self.assertRaises(OSError):
                    self.sb.apply_setup(self.c, opts, compact='400000')
        self.assertEqual((read(rec), read(sp)['env']), (was, {key: '400000'}))
        self.sb.apply_setup(self.c, {})
        self.assertNotIn(key, read(sp).get('env') or {})
        self.put(sp, {'env': {key: '300000'}})  # the person's own, while setup.json says nothing here is ours
        with shut(rec), self.assertRaises(OSError):
            self.sb.apply_setup(self.c, {})
        self.assertEqual(read(sp)['env'], {key: '300000'})

    def test_plan_reports_stay(self):
        p = self.put(self.sb._said_file(), {'work': self.limits(50)})
        with shut(p):
            self.sb.said_put({'default': self.limits(10)}, NOW)
        self.assertEqual(list(read(p)), ['work'])
        self.sb.said_put({'default': self.limits(10)}, NOW)
        self.assertEqual(sorted(read(p)), ['default', 'work'])

    def test_the_last_good_usage_report_stays(self):
        good = {'v': self.sb.ACCOUNT_V, 'report': {'at': NOW - 60}, 'tried': NOW - 60, 'error': None}
        p = self.put(self.sb._account_file(), good)

        def fails():
            raise RuntimeError('no answer')
        with shut(p):
            self.assertEqual(self.sb.refresh_account(NOW, fails)['error'], 'no answer')
        self.assertEqual(read(p), good)
        self.sb.refresh_account(NOW, fails)
        self.assertEqual((read(p)['report'], read(p)['error']), (good['report'], 'no answer'))

    def test_closed_chats_keep_their_flags(self):
        p = self.put(self.state / 'flags.json', {SID_A: {'launch': {'model': 'opus'}, 'all': [], 'other': [], 'ts': NOW, 'v': self.sb.FLAG_RECORD}})
        with mock.patch.object(self.sb, '_roster_args', return_value={'s2': ['--model', 'sonnet']}):
            with shut(p):
                self.sb.launch_flags([], NOW)
            self.assertEqual(list(read(p)), [SID_A])
            self.sb.launch_flags([], NOW)
            self.assertEqual(sorted(read(p)), sorted([SID_A, 's2']))

    def test_a_tool_index_without_tools_never_replaces_its_good_copy(self):
        p = self.put(self.sb.lib_root() / 'index.json', {'v': 1})
        bak = self.put(p.with_name('index.json.bak'), {'tools': {'one': {'current': 1}}})
        real, was = os.replace, read(bak)

        def held(a, b):  # it can't be put aside, and it can't be written either
            if '.bad-' in str(b) or str(b) == str(p):
                raise PermissionError(13, 'in use')
            return real(a, b)
        with mock.patch.object(os, 'replace', held), self.assertRaises(OSError):
            self.sb._lib_change(lambda tools: tools.update(two={'current': 1}))
        self.assertEqual(read(bak), was)
        self.sb._lib_change(lambda tools: tools.update(two={'current': 1}))
        self.assertEqual(sorted(read(p)['tools']), ['one', 'two'])

    def test_what_a_killed_writer_left_beside_the_tools_is_cleared(self):
        f = self.put(self.sb.lib_root() / 'index.json.1.2.tmp', {})
        os.utime(f, (NOW - 7200,) * 2)
        self.sb.sweep_tmp(NOW)
        self.assertFalse(f.exists())

    def test_budget_notices_that_were_shown_stay_so(self):
        p = self.put(self.state / 'budget_seen.json', {'a': '2027-01-15'})
        with shut(p):
            self.sb.budget_notice_sent('b', {'day': '2027-01-15'})
        self.assertEqual(read(p), {'a': '2027-01-15'})

    def test_accounts_are_not_forgotten_for_a_busy_moment(self):
        home = self.tmp / 'work-home'
        home.mkdir()
        p = self.put(self.sb.accounts_file(), {'v': 1, 'accounts': [{'id': 'work', 'name': 'Work', 'agent': 'claude', 'home': str(home)}]})

        def ids():
            return [a['id'] for a in self.sb.accounts_load()['accounts']]
        with shut(p):  # the first read of a new process
            self.assertEqual(ids(), [])
            for asked in (None, 'work'):
                with self.assertRaises(ValueError) as e:
                    self.sb.resolve_account(asked, str(self.root))
                self.assertIn("can't be read right now", str(e.exception))
            self.assertEqual(self.sb.resolve_account('default', str(self.root)), 'default')
        self.assertEqual(ids(), ['work'], 'the same file, and it opens now')
        os.utime(p, (NOW, NOW))
        with shut(p):
            self.assertEqual(ids(), ['work'], 'as it was last known')


@contextlib.contextmanager
def held_open(p):
    """Another program has p open and shares it with nobody, as an antivirus or a sync program does (Windows)."""
    import ctypes
    from ctypes import wintypes
    k = ctypes.WinDLL('kernel32', use_last_error=True)
    k.CreateFileW.argtypes = [wintypes.LPCWSTR, wintypes.DWORD, wintypes.DWORD, wintypes.LPVOID, wintypes.DWORD, wintypes.DWORD, wintypes.HANDLE]
    k.CreateFileW.restype, k.CloseHandle.argtypes = wintypes.HANDLE, [wintypes.HANDLE]
    h = k.CreateFileW(str(p), 0x80000000, 0, None, 3, 0, None)  # GENERIC_READ, no sharing, OPEN_EXISTING
    if h == wintypes.HANDLE(-1).value:
        raise ctypes.WinError(ctypes.get_last_error())
    try:
        yield
    finally:
        k.CloseHandle(h)


@unittest.skipUnless(sys.platform == 'win32', 'Windows only')
class WindowsTest(HelperBase):
    """The same with files that another program really holds."""

    def test_the_status_line_and_the_record_of_the_setup(self):
        sp, prev = self.put(self.c / 'settings.json', {'statusLine': OURS}), self.put(self.c / 'switchboard' / 'statusline.prev.json', THEIRS)
        rec = self.put(self.c / 'switchboard' / 'setup.json', {'added': {}})
        for p in (prev, rec):
            with held_open(p), self.assertRaises(OSError):
                self.sb.uninstall_folder(self.c)
            self.assertEqual((read(prev), read(sp)), (THEIRS, {'statusLine': OURS}))
        self.sb.uninstall_folder(self.c)
        self.assertEqual(read(sp)['statusLine'], THEIRS)

    def test_codex_hooks_reports_and_accounts(self):
        mine = {'hooks': {'Stop': [{'hooks': [{'type': 'command', 'command': 'my-hook'}]}]}}
        hooks, said = self.put(self.tmp / 'codex' / 'hooks.json', mine), self.put(self.sb._said_file(), {'work': self.limits(50)})
        accounts = self.put(self.sb.accounts_file(), {'v': 1, 'accounts': []})
        with held_open(hooks), self.assertRaises(OSError):
            self.sb.codex_write_hooks(hooks.parent, 'python3 sb.py codex-hook')
        with held_open(said):
            self.sb.said_put({'default': self.limits(10)}, NOW)
        with held_open(accounts), self.assertRaises(ValueError):
            self.sb.resolve_account(None, str(self.root))
        self.assertEqual((read(hooks), list(read(said))), (mine, ['work']))

    def test_a_store_of_the_server(self):
        p = self.put(self.tmp / 'a.json', {'v': 2})
        self.put(self.tmp / 'a.json.bak', {'v': 1})
        with held_open(p):
            self.assertEqual(durable.load(p, {}, dict)[0], {'v': 1})
            with self.assertRaises(durable.Broken):
                durable.put(p, '{"v": 1, "new": 1}', force=True)
        self.assertEqual(read(p), {'v': 2})


if __name__ == '__main__':
    unittest.main()
