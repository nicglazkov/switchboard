"""Which model an Antigravity chat runs on (#638): picking one for a new and an old chat, what the row says, and the list that comes by
itself. Against tests/fake_acp.py, which keeps a chat's model as agy 1.6.4 does."""
import io, json, os, time, unittest
from unittest import mock
from tests.helpers import until
from tests.test_acp_chats import ChatBase, WIN

ME = 'antigravity'


class ModelBase(ChatBase):
    def setUp(self):
        super().setUp()
        self.sb.agy_signed_put(True)
        self.list()

    def list(self):
        exe, ver = self.sb.agy_find()
        self.sb.agy_models_look(exe, ver)

    def runs(self, sid):
        """What agy says it runs on, once that is also what was picked."""
        r = self.row(sid)
        self.assertEqual((r['flags'], r['model']), (r['now'], r['now'].get('model')))
        return r['model'], r['now'].get('effort')

    def picked(self, sid):
        f = self.row(sid)['flags']
        return f.get('model'), f.get('effort')

    def change(self, sid, **kw):
        return self.rpc('resume', sid=sid, relaunch=True, **kw)

    def sets(self):
        """What was set, but for the mode, which is set before each message (tests/test_agy_mode.py)."""
        return [d for d in self.got('session/set_config_option') if d['params']['configId'] != 'mode']

    def texts(self):
        return [d['params']['prompt'][0]['text'] for d in self.got('session/prompt')]


class PickTest(ModelBase):
    def test_only_what_agy_listed(self):
        pick = self.sb.agy_pick
        self.assertEqual(pick(None), {})
        self.assertEqual(pick('gemini-helium', 'low'), {'model': 'gemini-helium', 'effort': 'low'})
        self.assertEqual(pick('gemini-helium-low'), {'model': 'gemini-helium', 'effort': 'low'})
        self.assertEqual(pick('gemini-helium'), {'model': 'gemini-helium'})
        self.assertEqual(pick('gemini-pro-orchestrator'), {'model': 'gemini-pro-orchestrator'})
        for bad in (('gemini-9', None), ('gemini-helium', 'high'), ('gemini-helium-low', 'medium'), ('gemini-pro-orchestrator', 'low'),
                    ('--model', None), (5, None), (['gemini-helium'], None), ('gemini-helium', 5), (None, 'low')):
            with self.assertRaises(ValueError, msg=bad):
                pick(*bad)
        with self.assertRaisesRegex(ValueError, 'It has gemini-4-neon, gemini-helium, gemini-pro-orchestrator'):
            pick('gemini-9')
        with self.assertRaisesRegex(ValueError, 'low or medium'):
            pick('gemini-helium', 'high')
        self.sb._agy_models_file().unlink()
        with self.assertRaisesRegex(ValueError, 'Check again'):
            pick('gemini-helium')
        self.assertEqual(pick(None, None), {})

    def test_an_unknown_one_makes_no_chat(self):
        for kw in ({'model': 'gemini-9'}, {'model': 'gemini-helium', 'effort': 'max'}, {'effort': 'low'}):
            r = self.rpc('start', agent=ME, folder='proj', prompt='hello', **kw)
            self.assertFalse(r['ok'], r)
        self.assertEqual((self.sb.acp_rows(time.time()), self.got('initialize')), ([], []))

    def test_helper_offers_model_changes(self):
        self.assertIn('agy_pick', self.sb.AGENT_FEATURES)
        self.assertTrue({'relaunch', 'model_once'} <= set(self.sb.agent_features_map()[ME]))


class WindowsListTest(ChatBase):
    def setUp(self):
        super().setUp()
        folder = self.fake / 'CLI tools'
        folder.mkdir()
        exe = self.fake / ('agy.cmd' if WIN else 'agy')
        os.environ['SB_AGY_EXE'] = str(exe.rename(folder / exe.name))
        self.exe, self.ver = self.sb.agy_find()
        self.sb.agy_signed_put(True)
        run = self.sb.subprocess.run
        self.calls = []

        def hidden(argv, **kw):
            self.assertEqual(argv[0], self.exe)
            self.assertEqual(kw['creationflags'], 0x08000000)
            self.assertEqual(kw['stdin'], self.sb.subprocess.DEVNULL)
            self.assertEqual(kw['stderr'], self.sb.subprocess.DEVNULL)
            if not WIN:
                kw.pop('creationflags')
            self.calls.append(argv[1:])
            return run(argv, **kw)

        for obj, key, value in ((self.sb, 'IS_WIN', True), (self.sb, '_agy_linux', lambda: False),
                                (self.sb.subprocess, 'run', hidden)):
            patch = mock.patch.object(obj, key, value)
            patch.start()
            self.addCleanup(patch.stop)

    def test_local_node_lists_once_after_status(self):
        (self.fake / 'signed_in').touch()
        self.assertTrue(self.sb.agy_models_due(time.time(), self.ver))
        self.sb.agy_models_alone(self.exe, self.ver)
        self.assertEqual(self.calls, [['login', '--status'], ['models']])
        self.assertFalse(self.sb.agy_models_due(time.time(), self.ver))
        self.assertEqual(self.sb.agy_pick('gemini-4-neon-high'), {'model': 'gemini-4-neon', 'effort': 'high'})

    def test_ssh_or_a_failed_status_never_starts_models(self):
        with mock.patch.dict(os.environ, SSH_CONNECTION='test'):
            self.assertFalse(self.sb.agy_models_due(time.time(), self.ver))
            self.sb.agy_models_alone(self.exe, self.ver)
            self.assertEqual(self.calls, [])
        self.sb.agy_models_alone(self.exe, self.ver)
        self.assertEqual(self.calls, [['login', '--status']])
        self.assertFalse(self.sb.agy_models_due(time.time(), self.ver))
        self.assertIs(self.sb.agy_signed()[0], True)

    def test_check_again_needs_a_fresh_yes_to_list_models(self):
        with mock.patch.object(self.sb, 'agy_find', return_value=(self.exe, self.ver)), \
                mock.patch.object(self.sb.subprocess, 'run', return_value=mock.Mock(returncode=2)) as run, \
                mock.patch.object(self.sb, 'agy_usage_soon'):
            self.sb.rpc_agy_account('accounts', {'refresh': True}, time.time())
            self.assertEqual([c.args[0] for c in run.call_args_list], [[self.exe, 'login', '--status']])
            self.assertIs(self.sb.agy_signed()[0], True)

    def test_a_late_status_does_not_start_models_after_logout(self):
        def status(*args, **kwargs):
            self.sb.agy_signed_put(False)
            return mock.Mock(returncode=0)

        for refresh in (False, True):
            self.sb.agy_signed_put(True)
            with mock.patch.object(self.sb.subprocess, 'run', side_effect=status) as run, \
                    mock.patch.object(self.sb, 'agy_find', return_value=(self.exe, self.ver)):
                if refresh:
                    self.sb.rpc_agy_account('accounts', {'refresh': True}, time.time())
                else:
                    self.sb.agy_models_alone(self.exe, self.ver)
            self.assertEqual(run.call_count, 1)
            self.assertIs(self.sb.agy_signed()[0], False)

    def test_first_status_yes_but_no_models_backs_off(self):
        self.sb._agy_signed_file().unlink()
        with mock.patch.object(self.sb.subprocess, 'run', side_effect=[mock.Mock(returncode=0), mock.Mock(returncode=1)]):
            self.sb.agy_models_alone(self.exe, self.ver)
        self.assertIs(self.sb.agy_signed()[0], True)
        self.assertFalse(self.sb.agy_models_due(time.time(), self.ver))
        self.assertTrue(self.sb.agy_models_due(time.time() + self.sb.AGY_MODELS_AGAIN_S + 1, self.ver))
        self.sb.agy_usage_soon(changed=True)
        self.assertTrue(self.sb.agy_models_due(time.time(), self.ver), "a new login does not inherit the delay")

    def test_terminal_status_failure_cannot_reuse_a_recent_yes(self):
        out = io.StringIO()
        run = mock.Mock(return_value=mock.Mock(returncode=2))
        with mock.patch.object(self.sb, 'agy_find', return_value=(self.exe, self.ver)), \
                mock.patch.object(self.sb, '_term_run', return_value=0), mock.patch.object(time, 'time', return_value=time.time()) as clock:
            self.sb.agy_signed_put(True, now=clock())
            self.sb.agy_term({'action': 'logout'}, run=run, out=out)
        self.assertEqual([c.args[0] for c in run.call_args_list], [[self.exe, 'login', '--status']])
        self.assertIn("didn't say", out.getvalue())

    def test_an_upgrade_does_not_advertise_the_previous_list(self):
        self.sb.agy_models_look(self.exe, self.ver)
        with mock.patch.object(self.sb, 'agy_find', return_value=(self.exe, '2.0.0')):
            self.assertNotIn('models', self.sb.agy_wire(time.time()))
            self.assertTrue(self.sb.agy_models_due(time.time(), '2.0.0'))
            self.assertEqual(self.sb.agy_pick(None), {})
            self.assertTrue(self.sb.agy_pick('gemini-4-neon'), 'a start never waits for the new list')

    def test_late_background_probe_cannot_replace_refresh(self):
        self.sb.agy_models_look(self.exe, self.ver)
        before = self.sb._agy_models_cached()
        self.sb.agy_models_look(self.exe, self.ver, probe=123,
                                run=lambda *a, **kw: mock.Mock(returncode=0, stdout='old-model\tOld'))
        self.assertEqual(self.sb._agy_models_cached(), before)

    def test_login_change_retires_the_list_and_a_late_result(self):
        self.sb.agy_models_look(self.exe, self.ver)
        self.assertIn('models', self.sb.agy_wire(time.time()))

        def late(*args, **kwargs):
            self.sb.agy_usage_soon(changed=True)
            return mock.Mock(returncode=0, stdout='earlier-model\tEarlier')

        self.sb.agy_models_look(self.exe, self.ver, run=late)
        self.assertNotIn('models', self.sb.agy_wire(time.time()))
        self.assertTrue(self.sb.agy_models_due(time.time(), self.ver))
        for name in ('earlier-model', 'gemini-4-neon'):
            with self.assertRaises(ValueError):
                self.sb.agy_pick(name)
        self.assertEqual(self.sb.agy_pick(None), {})

    def test_locked_list_keeps_the_previous_choices(self):
        (self.fake / 'signed_in').touch()
        self.sb.agy_models_alone(self.exe, self.ver)
        with mock.patch.object(self.sb, '_swap', side_effect=PermissionError()):
            self.sb.agy_models_alone(self.exe, '2.0.0')
        self.assertEqual(self.calls, [['login', '--status'], ['models']])
        self.assertEqual(self.sb.agy_pick('gemini-4-neon'), {'model': 'gemini-4-neon'})
        self.assertTrue(self.sb.agy_models_due(time.time(), '2.0.0'))


class ChatModelTest(ModelBase):
    def test_a_new_chat_with_a_model_and_an_effort(self):
        sid = self.start('hello', model='gemini-helium', effort='low')
        self.quiet(sid)
        self.assertEqual(self.lines(sid), ['user: hello', 'text: You wrote: hello'])
        self.assertEqual(self.runs(sid), ('gemini-helium', 'low'))
        f = (self.fake / 'got.txt').read_text().splitlines()
        order = [json.loads(x).get('method') for x in f]
        self.assertLess(order.index('session/set_config_option'), order.index('session/prompt'))

    def test_without_one_agy_picks_and_the_row_says_it(self):
        sid = self.start('')
        self.assertEqual(self.runs(sid), (None, None))
        self.ok('say', sid=sid, text='hello')
        self.quiet(sid)
        self.assertEqual(self.runs(sid), ('gemini-4-neon', 'high'))
        self.assertEqual(self.sets() + self.got('session/set_model'), [])

    def test_without_an_effort_agy_picks_that(self):
        sid = self.start('hello', model='gemini-helium')
        self.quiet(sid)
        self.assertEqual(self.runs(sid), ('gemini-helium', 'medium'))

    def test_a_model_without_efforts(self):
        sid = self.start('hello', model='gemini-pro-orchestrator')
        self.quiet(sid)
        self.assertEqual(self.runs(sid), ('gemini-pro-orchestrator', None))

    def test_an_agy_that_takes_only_whole_names(self):
        for kw, want in (({'effort': 'low'}, 'low'), ({}, 'low')):  # (the middle one of two is the lower)
            with mock.patch.dict(os.environ, FAKE_ACP_BE='old models'):
                sid = self.start('hello', model='gemini-helium', **kw)
                self.quiet(sid)
            self.assertEqual(self.runs(sid), ('gemini-helium', want))
        self.assertEqual({d['params']['modelId'] for d in self.got('session/set_model')}, {'gemini-helium-low'})

    def test_an_agy_that_takes_none_gets_no_message(self):
        with mock.patch.dict(os.environ, FAKE_ACP_BE='no models'):
            sid = self.start('hello', model='gemini-helium')
            self.quiet(sid)
        self.assertEqual(self.texts(), [])
        self.assertIn("wasn't sent", self.lines(sid)[-1])

    def test_one_reply_returns_to_the_previous_effort(self):
        sid = self.start('hello', model='gemini-helium', effort='low')
        self.quiet(sid)
        self.assertTrue(self.change(sid, model='gemini-4-neon', effort='high', model_once=True)['ok'])
        for text, expected in [('once', ('gemini-4-neon', 'high')), ('again', ('gemini-helium', 'low'))]:
            self.ok('say', sid=sid, text=text)
            self.quiet(sid)
            now = self.row(sid)['now']
            self.assertEqual((now['model'], now['effort']), expected)
            self.assertEqual(self.picked(sid), ('gemini-helium', 'low'))
        self.assertEqual(self.texts(), ['hello', 'once', 'again'])

    def test_changed_while_open_the_chat_goes_on(self):
        sid = self.start('hello')
        self.quiet(sid)
        job = self.change(sid, model='gemini-helium', effort='low')
        self.assertEqual(self.ok('job', id=job['job'])['sid'], sid)
        r = self.row(sid)
        self.assertEqual((r['flags'], r['now'], r['model']), ({'model': 'gemini-helium', 'effort': 'low'}, {'model': 'gemini-4-neon', 'effort': 'high'}, 'gemini-4-neon'),
                         'picked for the next message, and agy runs what it ran')
        self.assertEqual(len(self.texts()), 1, 'nothing is sent for it')
        self.ok('say', sid=sid, text='more')
        self.quiet(sid)
        self.assertEqual(self.lines(sid), ['user: hello', 'text: You wrote: hello', 'user: more', 'note: Now using gemini-helium (low).', 'text: You wrote: more'])
        self.assertEqual((self.runs(sid), len(self.got('session/new')), len(self.got('initialize'))), (('gemini-helium', 'low'), 1, 1))
        n = len(self.sets())
        self.ok('say', sid=sid, text='again')
        self.quiet(sid)
        self.assertEqual(len(self.sets()), n, 'said once')

    def test_changed_while_nothing_runs_with_a_message(self):
        sid = self.start('hello')
        self.quiet(sid)
        self.ok('stop', sid=sid)
        self.assertTrue(self.change(sid, model='gemini-helium', prompt='more')['ok'])
        self.quiet(sid)
        self.assertEqual((self.texts(), self.runs(sid)), (['hello', 'more'], ('gemini-helium', 'medium')))
        self.assertEqual((len(self.got('session/new')), len(self.got('session/resume'))), (1, 1))
        self.ok('stop', sid=sid)
        self.ok('say', sid=sid, text='again')
        self.quiet(sid)
        self.assertEqual(self.runs(sid), ('gemini-helium', 'medium'), 'agy kept it')

    def test_only_the_effort(self):
        sid = self.start('hello', model='gemini-helium', effort='low')
        self.quiet(sid)
        self.assertTrue(self.change(sid, effort='medium')['ok'])
        self.assertEqual(self.picked(sid), ('gemini-helium', 'medium'))

    def test_a_bad_change_changes_nothing(self):
        sid = self.start('hello')
        self.quiet(sid)
        before = self.sb.acp_get(sid)
        self.assertFalse(self.change(sid, model='gemini-9', prompt='more')['ok'])
        self.assertFalse(self.change(sid, model='gemini-helium', prompt='x' * 30_000)['ok'])
        self.assertEqual((self.sb.acp_get(sid), self.texts()), (before, ['hello']))
        self.on.clear()
        self.assertIn('turned off', self.change(sid, model='gemini-helium')['error'])

    def test_a_change_during_a_reply_waits_for_the_next_message(self):
        sid = self.start('work')
        until(lambda: any('Working' in x for x in self.lines(sid)), 'it works')
        self.assertTrue(self.change(sid, model='gemini-helium', effort='low')['ok'])
        self.assertTrue(self.ok('busy', sid=sid)['replying'], 'the reply goes on')
        self.assertTrue(self.change(sid, model='gemini-helium', effort='medium', prompt='hello', cut=True)['ok'])
        until(lambda: 'text: You wrote: hello' in self.lines(sid), 'it goes on', 30)
        self.quiet(sid)
        self.assertEqual(self.runs(sid), ('gemini-helium', 'medium'))

    def slow(self):
        (self.fake / 'slow').write_text('')
        self.addCleanup(lambda: (self.fake / 'slow').unlink(missing_ok=True))
        sid = self.start('hello', model='gemini-helium')
        until(lambda: (self.fake / 'choosing').exists(), 'the model is being set')
        return sid

    def test_stopped_while_the_model_is_set_nothing_is_sent(self):
        sid = self.slow()
        self.ok('interrupt', sid=sid)
        until(lambda: not list(self.sb._acp_file(sid, 'in').glob('*.json')), 'the stop is taken')
        (self.fake / 'slow').unlink()
        self.quiet(sid)
        self.assertEqual((self.texts(), self.lines(sid)), ([], ['user: hello', 'note: Not sent: hello']))
        self.ok('say', sid=sid, text='more')
        self.quiet(sid)
        self.assertEqual((self.texts(), self.runs(sid)), (['more'], ('gemini-helium', 'medium')))

    def test_the_chat_ended_while_the_model_is_set(self):
        sid = self.slow()
        self.ok('stop', sid=sid)
        # On Windows the stand-in's launcher can outlive it, which adds a note about it.
        lines = [n for n in self.lines(sid) if not (os.name == 'nt' and n.startswith('note: Still running'))]
        self.assertEqual((self.texts(), lines), ([], ['user: hello', 'note: Not sent: hello']))

    @unittest.skipIf(WIN, 'killing the cmd wrapper leaves the stand-in running')
    def test_agy_ends_while_the_model_is_set(self):
        sid = self.slow()
        os.kill(self.sb.acp_get(sid)['agent'], 9)
        self.quiet(sid)
        self.assertEqual(self.texts(), [])
        self.assertEqual(self.lines(sid)[-1], 'note: Not sent: hello')
        self.assertNotIn('may not have arrived', ' '.join(self.lines(sid)))

    def test_a_picked_model_that_is_gone_never_becomes_another_one(self):
        sid = self.start('hello', model='gemini-helium', effort='low')
        self.quiet(sid)
        self.ok('stop', sid=sid)
        (self.fake / 'gone').write_text('gemini-helium')
        self.ok('say', sid=sid, text='more')
        self.quiet(sid)
        self.assertEqual(self.texts(), ['hello'])
        self.assertIn("gemini-helium", self.lines(sid)[-1])
        self.assertIn("wasn't sent", self.lines(sid)[-1])
        self.assertTrue(self.change(sid, model='gemini-4-neon', prompt='more')['ok'])
        self.quiet(sid)
        self.assertEqual((self.texts(), self.runs(sid)[0]), (['hello', 'more'], 'gemini-4-neon'))

    def test_agy_changing_it_by_itself_is_said(self):
        sid = self.start('other model')
        self.quiet(sid)
        self.assertEqual(self.runs(sid), ('gemini-helium', 'low'))
        self.assertTrue([x for x in self.lines(sid) if 'gemini-helium' in x], self.lines(sid))


@unittest.skipIf(WIN, 'Linux keyring and file storage')
class ListTest(ChatBase):
    """The list for someone who was signed in before the update."""

    def setUp(self):
        super().setUp()
        (self.fake / 'signed_in').write_text('')
        (self.fake / 'in_file').write_text('')
        self.begun, self.quiet_look, self.linux = [], self.sb._agy_quiet, self.sb._agy_linux
        real = self.sb.subprocess.Popen
        def popen(argv, *a, **kw):
            if argv[-1] != 'agy-look':
                return real(argv, *a, **kw)
            self.begun.append(argv)
            return mock.Mock()
        for obj, k, v in ((self.sb.subprocess, 'Popen', popen), (self.sb, '_agy_quiet', lambda: True), (self.sb, '_agy_linux', lambda: True)):
            p = mock.patch.object(obj, k, v)
            p.start()
            self.addCleanup(p.stop)
        self.sb.agy_find()

    def poll(self, at=0):
        """One list, and the process it may have started."""
        n = len(self.begun)
        w = self.sb.agy_or_nothing(time.time() + at).get(ME)
        if len(self.begun) > n:
            self.sb.agy_look()
        return w

    def ran(self):
        f = self.fake / 'cli.txt'
        return f.read_text().splitlines() if f.exists() else []

    def an_hour_later(self):
        f = self.sb._agy_models_file()
        self.sb._jput(f, dict(self.sb._jdict(f), tried=time.time() - self.sb.AGY_MODELS_AGAIN_S - 1))

    def test_it_comes_by_itself_once(self):
        self.sb.agy_signed_put(True)
        self.assertNotIn('models', self.poll())
        self.assertEqual(len(self.poll()['models']), 5)
        for i in range(3):
            self.poll(i)
        self.assertEqual((len(self.begun), self.ran()), (1, ['login --status', 'models']))

    def test_again_when_agy_is_another_version(self):
        self.sb.agy_signed_put(True)
        self.poll()
        with mock.patch.dict(os.environ, FAKE_ACP_VERSION='1.9.0'):
            exe = os.environ['SB_AGY_EXE']
            os.utime(exe, (1, 1))
            self.poll()  # (sees the file has changed, and asks its version)
            self.poll()
            self.poll()
        self.assertEqual(self.ran().count('models'), 2)

    def test_a_list_from_before_the_version_was_kept_is_asked_again(self):
        self.sb.agy_signed_put(True)
        self.sb._jput(self.sb._agy_models_file(), {'models': [{'id': 'old', 'label': 'Old'}]})
        self.poll()
        self.assertEqual(len(self.poll()['models']), 5)

    def test_it_comes_before_anybody_looked(self):
        """A new helper beside an agy that was signed in long ago: no Check again is needed first."""
        self.assertIsNone(self.sb.agy_signed()[0])
        self.poll()
        w = self.poll()
        self.assertEqual((len(w['models']), w['signed_in'], self.ran()), (5, True, ['login --status', 'models']))

    def test_a_no_before_anybody_looked_does_not_hold_up_the_first_sign_in(self):
        (self.fake / 'signed_in').unlink()
        (self.fake / 'in_file').unlink()
        for _ in range(3):
            self.poll()
        for _ in range(3):
            self.an_hour_later()
            self.poll()
        self.assertEqual((self.sb.agy_signed()[0], self.ran()), (None, ['login --status', 'login --status (file) (no bus)']),
                         'asked once, not every hour, and not for models')
        (self.fake / 'signed_in').write_text('')
        self.sb.agy_signed_put(True)  # a chat found out
        self.poll()
        self.assertEqual(len(self.poll()['models']), 5)

    def test_before_anybody_looked_nothing_opens_a_window(self):
        with mock.patch.object(self.sb, '_agy_quiet', lambda: False), mock.patch.object(self.sb, '_agy_linux', lambda: False):
            self.poll()
            self.assertEqual((self.poll()['models_why'], self.ran(), self.sb.agy_signed()[0]), ('prompt', [], None))
        self.poll()
        self.assertEqual(self.ran(), [], 'not at every list')
        self.an_hour_later()
        self.poll()
        self.assertEqual(len(self.poll()['models']), 5, 'agy was never asked, so it is once the keychain is open')

    def test_never_while_it_is_signed_out_or_off(self):
        self.sb.agy_signed_put(False)
        self.poll()
        self.sb.agy_signed_put(True)
        self.on.clear()
        self.assertIsNone(self.poll())
        self.sb.agy_look()  # one that was started just before it was turned off
        self.assertEqual((self.begun, self.ran()), ([], []))

    def test_nothing_is_asked_where_a_window_could_come_up(self):
        self.sb.agy_signed_put(True)
        with mock.patch.object(self.sb, '_agy_quiet', lambda: False):
            with mock.patch.object(self.sb, '_agy_linux', lambda: False):
                self.poll()
                self.assertEqual(self.poll()['models_why'], 'prompt', 'and it says why there is none')
                with self.assertRaisesRegex(ValueError, 'password prompt'):
                    self.sb.agy_pick('gemini-helium')
            self.assertEqual(self.ran(), [])
            self.sb._agy_models_file().unlink()
            self.poll()
        self.assertEqual(self.ran(), ['login --status (file) (no bus)', 'models (file) (no bus)'], 'its file has no prompt, so on Linux that can be asked')
        self.assertEqual(len(self.poll()['models']), 5)
        self.assertNotIn('models_why', self.poll())

    def test_a_locked_keyring_and_nothing_in_its_file(self):
        self.sb.agy_signed_put(True)
        (self.fake / 'in_file').unlink()
        with mock.patch.object(self.sb, '_agy_quiet', lambda: False):
            self.poll()
            self.assertEqual((self.ran(), self.poll()['models_why']), (['login --status (file) (no bus)'], 'prompt'))

    def test_a_sign_in_known_to_be_in_its_file_is_looked_for_only_there(self):
        self.sb.agy_signed_put(True, in_file=True)
        self.poll()
        self.assertEqual(self.ran(), ['login --status (file) (no bus)', 'models (file) (no bus)'])

    def test_signed_out_meanwhile_it_is_not_asked_for_models(self):
        self.sb.agy_signed_put(True)
        for f in ('signed_in', 'in_file'):
            (self.fake / f).unlink()
        self.poll()
        self.poll()
        both = ['login --status', 'login --status (file) (no bus)']
        self.assertEqual(self.ran(), both, 'and not at every poll')
        self.an_hour_later()
        self.poll()
        self.assertEqual(self.ran(), both * 2)

    def test_when_it_can_look_with_nobody_there(self):
        self.sb._agy_linux = self.linux
        for plat, busctl, ring, want in (('linux', '/x', True, True), ('linux', '/x', False, False), ('linux', None, True, False), ('win32', None, True, False)):
            with mock.patch.object(self.sb.sys, 'platform', plat), mock.patch.object(self.sb.shutil, 'which', lambda *a, **k: busctl), \
                    mock.patch.object(self.sb, '_agy_keyring', lambda: ring):
                self.assertIs(self.quiet_look(), want, (plat, busctl, ring))
        for is_open in (True, False):
            with mock.patch.object(self.sb.sys, 'platform', 'darwin'), mock.patch.object(self.sb, '_mac_keychain_open', lambda: is_open):
                self.assertIs(self.quiet_look(), is_open)


if __name__ == '__main__':
    unittest.main()
