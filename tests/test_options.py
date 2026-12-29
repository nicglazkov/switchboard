"""Opt-in settings (server/options.py): off for a new server, on once for one that ran before, sent with every poll,
and each feature falls back to what it does without Claude when its setting is off."""
import json, os, shutil, sys, tempfile, threading, unittest
from pathlib import Path
from unittest import mock
from tempfile import mkdtemp
if not all((Path(__file__).resolve().parents[1] / f).is_file() for f in ['agent/sb.py', 'server/options.py', 'server/server.py']):
    raise unittest.SkipTest('Required sources are missing')

from tests.helpers import fresh_sb, sb_options, server_main, user, assistant, write_transcript
import tests.test_auto as ta
from tests.test_rpc import RpcBase, NOW as RPC_NOW, SID_A
from tests.test_week_history import MACH

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'server'))
import fleet, options, server  # noqa: E402

KEYS = ('ai_ask_cards', 'ai_chat_names', 'ai_auto_machine', 'ai_stop_check', 'setup_subagent_rule', 'setup_explore_agent',
        'setup_compact_window', 'setup_shared_context', 'setup_own_codex')


def app_at(state, cfg=None):
    return server.App(fleet.Fleet(MACH, lambda *a, **k: {'ok': True, 'sessions': []}), state_dir=state, web_dir=state,
                      sleep=lambda s: None, poll_every=0, cfg_dir=cfg or Path(mkdtemp()))


class ServerOptionsTest(unittest.TestCase):
    def test_the_keys_match_the_agents(self):
        self.assertEqual(options.KEYS, KEYS)
        self.assertEqual(fresh_sb(tempfile.mkdtemp()).OPTION_KEYS, KEYS)

    def test_a_new_server_starts_with_every_option_off(self):
        app = app_at(Path(mkdtemp()))
        self.assertEqual(app.options(), {k: False for k in KEYS})
        self.assertIn(options.MIGRATION, app.prefs()['migrations'])

    def test_a_server_that_ran_before_turns_them_on_once(self):
        state = Path(mkdtemp())
        (state / 'prefs.json').write_text('{}')  # from before this change
        app = app_at(state)
        self.assertEqual(app.options(), {k: k not in options.OFF_KEYS for k in KEYS})
        app.post('/api/prefs', {'ai_chat_names': False})
        again = app_at(state)  # a restart: the migration never runs twice
        self.assertFalse(again.options()['ai_chat_names'])
        self.assertTrue(again.options()['ai_ask_cards'])

    def test_an_option_that_came_later_is_on_only_where_claude_already_reads_chats(self):
        # "Check before stopping" (0.9.6) sends command lines and messages to Claude, like the other Claude options
        for stored, want in (({'ai_ask_cards': True}, True), ({'ai_chat_names': False, 'setup_explore_agent': True}, False)):
            state = Path(mkdtemp())
            (state / 'prefs.json').write_text(json.dumps(dict(stored, migrations=[options.MIGRATION])))  # a 0.9.5 server
            app = app_at(state)
            self.assertEqual(app.options()['ai_stop_check'], want, stored)
            self.assertEqual(app.prefs()['migrations'], list(options.MIGRATIONS))
            app.post('/api/prefs', {'ai_stop_check': not want})
            self.assertEqual(app_at(state).options()['ai_stop_check'], not want, 'once: what the user set stays')

    def test_legacy_defaults_do_not_replace_explicit_off_choices(self):
        for markers in (None, [options.MIGRATION], 42):
            state = Path(mkdtemp())
            stored = dict(ai_chat_names=False, ai_ask_cards=True, ai_stop_check=False)
            if markers is not None:
                stored['migrations'] = markers
            (state / 'prefs.json').write_text(json.dumps(stored))
            for _ in range(2):
                chosen = app_at(state).options()
                self.assertTrue(chosen['ai_ask_cards'])
                self.assertFalse(chosen['ai_chat_names'])
                self.assertFalse(chosen['ai_stop_check'])

    def test_an_empty_state_folder_is_new(self):
        state = Path(mkdtemp())
        (state / 'config').mkdir()
        self.assertFalse(any(app_at(state).options().values()))

    def test_get_and_post(self):
        app = app_at(Path(mkdtemp()))
        p = app.get('/api/prefs')
        self.assertEqual([o['key'] for o in p['options']], list(KEYS))
        for o in p['options']:
            self.assertFalse(o['on'])
            self.assertIn(o['kind'], ('ai', 'setup'))
            for words in (o['label'], o['explain'], o['off']):
                self.assertTrue(words and '\u2014' not in words, o)
        self.assertIn('to Claude', next(o for o in p['options'] if o['key'] == 'ai_ask_cards')['explain'])
        r = app.post('/api/prefs', {'ai_ask_cards': True, 'setup_explore_agent': True})
        self.assertTrue(r['ai_ask_cards'] and r['setup_explore_agent'] and not r['ai_chat_names'])
        p = app.get('/api/prefs')
        self.assertEqual({o['key'] for o in p['options'] if o['on']}, {'ai_ask_cards', 'setup_explore_agent'})
        self.assertTrue(app.sessions()['prefs']['ai_ask_cards'])
        with self.assertRaises(server.HttpError):
            app.post('/api/prefs', {'ai_chat_names': 'yes'})

    def test_other_settings_keep_the_options(self):
        app = app_at(Path(mkdtemp()))
        app.post('/api/prefs', {'ai_auto_machine': True})
        app.post('/api/prefs', {'summary_model': 'sonnet'})
        app._remember({'model': 'opus'})
        self.assertTrue(app.options()['ai_auto_machine'])

    def test_push_says_whether_it_is_set_up(self):
        app = app_at(Path(mkdtemp()))
        p = app.get('/api/prefs')['push']
        self.assertFalse(p['ready'])
        self.assertIn('apns.json', p['explain'])
        self.assertEqual(p['setup'], '~/.config/switchboard/apns.json')
        app.push_ready = True
        p = app.get('/api/prefs')['push']
        self.assertTrue(p['ready'])
        self.assertIn('Apple', p['explain'])
        self.assertIsNone(p['setup'])

    def test_every_poll_carries_them(self):
        app = app_at(Path(mkdtemp()))
        app.post('/api/prefs', dict({k: False for k in KEYS}, antigravity=False, opencode=False, copilot=False))
        self.assertEqual(app.fleet._list_req(app.fleet.machines['desk'])['options'], {k: False for k in (*KEYS, 'acp_chats', 'acp_cards', 'opencode_chats', 'copilot_chats')})
        app.post('/api/prefs', {'ai_chat_names': True})
        self.assertTrue(app.fleet._list_req(app.fleet.machines['desk'])['options']['ai_chat_names'])

    def test_the_csp_names_no_font_service(self):
        self.assertNotIn('googleapis', server.CSP)
        self.assertNotIn('gstatic', server.CSP)


class FirstStartTest(unittest.TestCase):
    """main() itself, up to the App it makes: it takes the lock and writes the machine list before that (#276)."""
    class Made(Exception):
        pass

    def start(self, cfg, state):
        made, real = [], server.App

        def app(*a, **kw):
            made.append(real(*a, **kw))
            raise self.Made  # before main announces, polls or listens
        with self.assertRaises(self.Made):
            server_main(server, cfg, state, app)
        return made[0]

    def folders(self):
        return Path(mkdtemp()) / 'cfg', Path(mkdtemp()) / 'state'

    def test_a_new_install_starts_with_every_option_off(self):
        cfg, state = self.folders()
        self.assertEqual(self.start(cfg, state).options(), {k: False for k in KEYS})
        self.assertTrue((cfg / 'fleet.json').exists())
        self.assertEqual(self.start(cfg, state).options(), {k: False for k in KEYS}, 'and after a restart')

    def test_what_the_installer_and_the_hub_leave_is_not_an_earlier_server(self):
        cfg, state = self.folders()
        for f in ('app/server/server.py', 'python/bin/python3', 'logs/install.log', 'run/server.pid', 'downloads/sb.py', 'nodes.json',
                  'node.log', 'machines.json'):
            (state / f).parent.mkdir(parents=True, exist_ok=True)
            (state / f).write_text('{}')
        cfg.mkdir(parents=True)
        (cfg / 'server.json').write_text(json.dumps({'bind': ['127.0.0.1'], 'hosts': [], 'origins': []}))
        self.assertEqual(self.start(cfg, state).options(), {k: False for k in KEYS})

    def test_a_start_leaves_nothing_behind_for_other_tests(self):
        threads = set(threading.enumerate())
        self.start(*self.folders())
        self.assertIsNone(server.REPEATS)
        self.assertEqual(set(threading.enumerate()) - threads, set())

    def test_a_first_start_that_stopped_half_way_is_still_new(self):
        cfg, state = self.folders()
        with self.assertRaises(self.Made):
            server_main(server, cfg, state, mock.Mock(side_effect=self.Made))
        self.assertTrue((cfg / 'fleet.json').exists())
        self.assertEqual(self.start(cfg, state).options(), {k: False for k in KEYS})

    def test_an_install_that_ran_before_keeps_its_settings(self):
        cfg, state = self.folders()
        state.mkdir(parents=True)
        (state / 'prefs.json').write_text('{}')  # from before the settings existed
        self.assertEqual(self.start(cfg, state).options(), {k: k not in options.OFF_KEYS for k in KEYS})
        self.assertNotIn(options.ANSWERED, json.loads((state / 'prefs.json').read_text()))
        cfg, state = self.folders()
        state.mkdir(parents=True)  # one that has run since, whoever turned them on
        was = json.dumps({'ai_chat_names': True, 'migrations': list(options.MIGRATIONS)}).encode()
        (state / 'prefs.json').write_bytes(was)
        self.assertEqual(self.start(cfg, state).options(), {k: k == 'ai_chat_names' for k in KEYS})
        self.assertEqual((state / 'prefs.json').read_bytes(), was, 'not a byte of it changes, so it can still be asked')

    def test_no_computer_is_told_until_someone_chooses_here(self):
        def polled(app, features=('options_part',)):
            app.fleet.state['lap'] = {'features': list(features)}
            req = app.fleet._list_req({'name': 'lap', 'target': 'node:lap'})
            self.assertEqual(req['verb'], 'list')
            return {k: req[k] for k in ('options', 'options_part', 'compact_at', 'summary_model') if k in req}
        nothing = {'options': {}, 'options_part': True}
        for lose in ('new', 'prefs.json'):  # a new data folder, and one that lost only that file
            with self.subTest(lose):
                cfg, state = self.folders()
                if lose != 'new':
                    self.start(cfg, state).post('/api/prefs', {'ai_chat_names': True})
                    (state / lose).unlink()
                self.assertEqual(polled(self.start(cfg, state)), nothing)
                app = self.start(cfg, state)
                self.assertEqual(polled(app), nothing, 'nor after a restart')
                app.post('/api/setup/options', {})
                app.post('/api/prefs', {'hide_alert_text': True})
                self.assertEqual(polled(app), nothing, 'nor when something else is saved')
                self.assertEqual(polled(app, ()), {})
                app.post('/api/prefs', {'ai_chat_names': True})
                one = {'options': {'ai_chat_names': True}, 'options_part': True}
                self.assertEqual(polled(app), one, 'only the one that was chosen')
                self.assertEqual(polled(self.start(cfg, state)), one)
                self.assertEqual(polled(app, ()), {}, 'an older helper would turn the others off')
                rows = {o['key']: o for o in app.get('/api/prefs')['options']}
                self.assertEqual({k for k, o in rows.items() if o['chosen']}, {'ai_chat_names'})
                self.assertTrue(rows['ai_auto_machine']['explain'].startswith(options.NOT_CHOSEN))
                self.assertFalse(rows['ai_chat_names']['explain'].startswith(options.NOT_CHOSEN))
                app.post('/api/prefs', {'setup_compact_window': True})
                self.assertEqual(polled(app)['compact_at'], options.COMPACT_DEFAULT, 'the switch shows its size')
                app.post('/api/prefs', {'antigravity': True, 'summary_model': 'sonnet'})
                self.assertEqual(polled(app)['options'], {'ai_chat_names': True, 'setup_compact_window': True, 'acp_chats': True, 'acp_cards': True})
                self.assertEqual(polled(app)['summary_model'], 'sonnet')

    def test_setup_chooses_all_it_showed(self):
        app = self.start(*self.folders())
        app.post('/api/setup/options', {'ai_chat_names': True, 'answered': True})
        for features in (['options_part'], []):
            app.fleet.state['lap'] = {'features': features}
            self.assertEqual(app.fleet._list_req({'name': 'lap', 'target': 'node:lap'})['options'], {k: k == 'ai_chat_names' for k in KEYS})
        self.assertTrue(all(o['chosen'] for o in app.get('/api/prefs')['options']))

    def test_a_missing_prefs_file_turns_nothing_on(self):
        def history(state):
            shutil.rmtree(state)

        def prefs(state):
            (state / 'prefs.json').unlink()
            (state / 'names.json').write_text('{}')
        for lose in (history, prefs):
            with self.subTest(lose.__name__):
                cfg, state = self.folders()
                self.start(cfg, state)
                lose(state)
                self.assertTrue((cfg / 'fleet.json').exists())
                self.assertEqual(self.start(cfg, state).options(), {k: False for k in KEYS})

    def test_a_new_install_is_recorded_as_answered(self):
        cfg, state = self.folders()
        self.start(cfg, state).post('/api/prefs', {'ai_chat_names': True})
        self.start(cfg, state)
        self.assertIs(json.loads((state / 'prefs.json').read_text()).get('opt_in_answered'), True, 'also after a save and a restart')

    def test_a_lost_prefs_file_turns_nothing_on(self):
        cfg, state = self.folders()
        state.mkdir(parents=True)
        (state / 'prefs.json').write_text('')
        app = self.start(cfg, state)
        self.assertEqual(app.options(), {k: False for k in KEYS})
        self.assertFalse((state / 'prefs.json').exists(), 'still known to be lost')


class SetupOptionsTest(unittest.TestCase):
    """GET and POST /api/setup/options: what the setup screens and the terminal installer show and save."""
    Made, start, folders = FirstStartTest.Made, FirstStartTest.start, FirstStartTest.folders  # the helpers, not its tests

    def on(self, app):
        return {o['key'] for o in app.get('/api/setup/options')['options'] if o['on']}

    def test_a_new_server_lists_everything_off_with_its_words(self):
        app = self.start(*self.folders())
        d = app.get('/api/setup/options')
        self.assertEqual([o['key'] for o in d['options']], list(KEYS) + ['notifications'])
        self.assertEqual((self.on(app), d['new']), (set(), []))
        self.assertFalse(any(app.prefs()['notify'].values()))
        for o in d['options']:
            for k in ('label', 'does', 'sends', 'off', 'where'):
                self.assertTrue(o[k] and '\u2014' not in o[k] and '{' not in o[k], (o['key'], k))
            self.assertEqual(o['usage'] == options.PLAN, o['kind'] == 'ai', o['key'])
        shown = {o['key']: o['explain'] for o in app.get('/api/prefs')['options']}  # Settings says the same thing
        for o in d['options'][:-1]:
            self.assertTrue(o['does'] in shown[o['key']] and o['sends'] in shown[o['key']])

    def test_phone_alerts_match_what_setup_promises(self):
        app = self.start(*self.folders())
        row = next(o for o in app.get('/api/setup/options')['options'] if o['key'] == 'notifications')
        self.assertIn('questions and held messages', row['does'])
        self.assertNotIn('finished tasks', row['does'])
        app.post('/api/setup/options', {'notifications': True})
        self.assertEqual({k for k, v in app.prefs()['notify'].items() if v}, {'ask', 'held'})

    def test_every_setting_is_written_with_every_field(self):
        for o in options.SETUP:
            with self.subTest(setting=o[0]):
                self.assertEqual(len(o), 7, 'key, kind, label, what it does, what it sends or changes, plan use, when off')
                self.assertTrue(all(isinstance(w, str) for w in o))
                self.assertIn(o[1], options.WHERE)
                self.assertTrue(all(w.strip() for i, w in enumerate(o) if i != 5), 'only the plan use may be empty')
                self.assertTrue(o[6].startswith('When off, '), o[6])
        self.assertEqual(len(set(options.SETUP_KEYS)), len(options.SETUP))

    def test_one_badly_written_setting_is_left_out_and_the_rest_still_show(self):
        whole = [o['key'] for o in options.setup_view({})['options']]
        for bad in (('setup_bad', 'setup', 'Old way', 'Does it.', 'When off, nothing.'), ('setup_bad', 'setup', 'x', None, 'x', '', 'x')):
            with mock.patch.multiple(options, OPTIONS=(bad,) + options.OPTIONS, SETUP=(bad,) + options.SETUP,
                                     KEYS=('setup_bad',) + options.KEYS, SETUP_KEYS=('setup_bad',) + options.SETUP_KEYS), \
                    mock.patch('sys.stderr') as err:
                app = self.start(*self.folders())
                d = app.get('/api/setup/options')
                self.assertEqual([o['key'] for o in d['options']], whole)
                self.assertNotIn('setup_bad', d['new'])
                self.assertEqual([o['key'] for o in app.get('/api/prefs')['options']], whole[:-1])
                self.assertEqual(self.on(app), set())
                self.assertIn('setup_bad', ''.join(str(c.args[0]) for c in err.write.call_args_list))

    def test_choices_are_saved_together_or_not_at_all(self):
        cfg, state = self.folders()
        app = self.start(cfg, state)
        for bad in ({'ai_chat_names': True, 'nope': True}, {'ai_chat_names': True, 'ai_ask_cards': 'on'}):
            with self.assertRaises(server.HttpError) as e:
                app.post('/api/setup/options', bad)
            self.assertEqual(e.exception.code, 400)
            self.assertEqual(self.on(app), set())
        app.post('/api/setup/options', {'ai_chat_names': True, 'notifications': True})
        self.assertEqual(self.on(app), {'ai_chat_names', 'notifications'})
        self.assertEqual(app.prefs()['notify'], {k: k in options.NOTIFY_DEFAULT_ON for k in options.NOTIFY_KEYS})
        app.post('/api/setup/options', {})
        self.assertEqual(self.on(self.start(cfg, state)), {'ai_chat_names', 'notifications'}, 'and after a restart')

    def test_setup_undo_restores_the_exact_alert_mix_and_checks_for_later_edits(self):
        app = self.start(*self.folders())
        app.post('/api/prefs', {'notify': {'held': True}})
        before = app.prefs()['notify']
        result = app.post('/api/setup/options', {'notifications': False, 'ai_chat_names': False})
        self.assertEqual(result['changed'], ['notifications'])
        undo = {'restore_notify': result['undo_notify']}
        with self.assertRaises(server.HttpError) as e:
            app.post('/api/setup/options', undo)
        self.assertEqual(e.exception.code, 403)
        for _ in range(2):
            app.post('/api/setup/options', undo, ua='SwitchboardDesktop')
            self.assertEqual(app.prefs()['notify'], before)
        app.post('/api/prefs', {'notify': {k: True for k in options.NOTIFY_KEYS}})
        with self.assertRaises(server.HttpError) as e:
            app.post('/api/setup/options', undo, ua='SwitchboardDesktop')
        self.assertEqual(e.exception.code, 409)
        with self.assertRaises(server.HttpError):
            app.post('/api/setup/options', {'restore_notify': {'was': {}, 'now': {}}}, ua='SwitchboardDesktop')
        self.assertTrue(all(app.prefs()['notify'].values()))

    def test_the_kinds_of_notification_picked_in_settings_stay(self):
        app = self.start(*self.folders())
        app.post('/api/prefs', {'notify': {'held': True}})
        app.post('/api/setup/options', {'notifications': True})
        self.assertEqual([k for k, v in app.prefs()['notify'].items() if v], ['held'])
        app.post('/api/setup/options', {'notifications': False})
        self.assertFalse(any(app.prefs()['notify'].values()))

    def test_an_update_keeps_choices_and_mentions_a_new_setting_once(self):
        cfg, state = self.folders()
        self.start(cfg, state).post('/api/setup/options', {'ai_ask_cards': True, 'notifications': True})
        before_setup, ancient = Path(mkdtemp()), Path(mkdtemp())  # from before setup asked, and before any of them
        (before_setup / 'prefs.json').write_text(json.dumps({'ai_chat_names': True, 'migrations': list(options.MIGRATIONS)}))
        (ancient / 'names.json').write_text('{}')
        extra = ('ai_new_thing', 'ai', 'New thing', 'Does it.', 'It goes to Claude.', options.PLAN, 'When off, nothing.')
        with mock.patch.multiple(options, OPTIONS=options.OPTIONS + (extra,), SETUP=options.SETUP + (extra,),
                                 KEYS=options.KEYS + ('ai_new_thing',), SETUP_KEYS=options.SETUP_KEYS + ('ai_new_thing',)):
            for at, had, new in (((cfg, state), {'ai_ask_cards', 'notifications'}, ['ai_new_thing']),
                                 ((Path(mkdtemp()), before_setup), {'ai_chat_names', 'notifications'}, ['setup_own_codex', 'ai_new_thing'])):
                app = self.start(*at)
                self.assertEqual(self.on(app), had)
                self.assertEqual(app.get('/api/setup/options')['new'], new)
                app.post('/api/setup/options', {})
                again = self.start(*at)
                self.assertEqual((self.on(again), again.get('/api/setup/options')['new']), (had, []))
            self.assertNotIn('ai_new_thing', self.on(self.start(Path(mkdtemp()), ancient)))

    def test_a_server_that_lost_its_prefs_keeps_its_phone_notifications(self):
        cfg, state = self.folders()
        self.start(cfg, state)
        (state / 'prefs.json').unlink()
        self.assertEqual(self.on(self.start(cfg, state)), {'notifications'})

    def test_a_kind_of_notification_added_later_follows_the_choice(self):
        self.assertEqual(options.notify_clean({}), {k: k in options.NOTIFY_DEFAULT_ON for k in options.NOTIFY_KEYS})
        self.assertTrue(options.notify_clean({'held': False, 'jobs': True})['ask'])
        self.assertFalse(options.notify_clean({'held': False, 'jobs': True})['finished'])
        self.assertFalse(any(options.notify_clean({'held': False, 'jobs': False}).values()))


class AskOnceTest(unittest.TestCase):
    """The one question to an install from before #276 was fixed: keep what that bug turned on, or turn it off."""
    ON = {k: k not in options.OFF_KEYS for k in KEYS}

    def old(self, **prefs):
        state = Path(mkdtemp())
        (state / 'prefs.json').write_text(json.dumps(dict(self.ON, migrations=list(options.MIGRATIONS), options_seen=list(KEYS) + ['notifications'], **prefs)))
        return state

    def raw(self, state):
        return json.loads((state / 'prefs.json').read_text())

    def test_an_old_server_is_asked_and_nothing_changes_until_it_answers(self):
        state = self.old()
        was = (state / 'prefs.json').read_bytes()
        app = app_at(state)
        keys = [k for k in KEYS if self.ON[k]]
        self.assertEqual(app.get('/api/sessions')['optional'], {'ask': keys, 'new': []})
        d = app.get('/api/setup/options')
        self.assertEqual((d['ask']['keys'], d['ask']['keep'], d['ask']['off']), (keys, 'Keep them on', 'Turn them off'))
        self.assertIsNone(d['news'])
        for bad in ({}, {'answer': 'later'}, {'answer': True}, []):
            with self.assertRaises(server.HttpError) as e:
                app.post('/api/setup/options/answer', bad)
            self.assertEqual(e.exception.code, 400)
        self.assertEqual((state / 'prefs.json').read_bytes(), was)
        self.assertEqual(app_at(state).get('/api/sessions')['optional']['ask'], keys, 'still there after a restart')

    def test_each_answer_is_saved_once_for_every_device(self):
        for answer, want in (('keep', self.ON), ('off', {k: False for k in KEYS})):
            state = self.old(kept='yes')
            app = app_at(state)
            d = app.post('/api/setup/options/answer', {'answer': answer})
            self.assertEqual((d['took'], d['ask'], app.options()), (True, None, want))
            self.assertEqual((self.raw(state)[options.ANSWERED], self.raw(state)['kept']), (True, 'yes'))
            for a in (app, app_at(state)):
                self.assertNotIn('optional', a.get('/api/sessions'))
            other = {'keep': 'off', 'off': 'keep'}[answer]
            self.assertIs(app.post('/api/setup/options/answer', {'answer': other})['took'], False)
            self.assertEqual(app.options(), want, 'a second device changes nothing')

    def test_a_choice_in_setup_is_the_answer(self):
        for change in ({}, {'ai_chat_names': False}):
            state = self.old()
            app = app_at(state)
            app.post('/api/setup/options', change)  # the OK button, or --set: not an answer
            self.assertTrue(app.get('/api/sessions')['optional']['ask'])
            with self.assertRaises(server.HttpError):
                app.post('/api/setup/options', {'answered': 'yes'})
            d = app.post('/api/setup/options', dict(change, answered=True))
            self.assertIsNone(d['ask'])
            self.assertEqual(app.options(), dict(self.ON, **change))
            self.assertNotIn('optional', app_at(state).get('/api/sessions'))

    def test_two_devices_answering_at_once(self):
        for _ in range(20):
            app, got, gate = app_at(self.old()), {}, threading.Barrier(2)

            def say(answer):
                gate.wait()
                got[answer] = app.post('/api/setup/options/answer', {'answer': answer})['took']
            ts = [threading.Thread(target=say, args=(a,)) for a in options.ANSWERS]
            [t.start() for t in ts]
            [t.join() for t in ts]
            self.assertEqual(sorted(got.values()), [False, True])
            self.assertEqual(app.options(), self.ON if got['keep'] else {k: False for k in KEYS}, 'all of the first answer')

    def test_a_new_server_is_never_asked(self):
        state = Path(mkdtemp())
        (state / 'prefs.json').write_text(json.dumps(options.fresh()))  # as a first start leaves it
        app = app_at(state)
        app.post('/api/prefs', {'ai_chat_names': True})
        self.assertNotIn('optional', app.get('/api/sessions'))
        self.assertIs(app.post('/api/setup/options/answer', {'answer': 'off'})['took'], False)
        self.assertTrue(app.options()['ai_chat_names'])

    def test_an_old_app_works_as_before_and_does_not_answer(self):
        state = self.old()
        app = app_at(state)
        app.post('/api/prefs', {'summary_model': 'sonnet'})
        app.post('/api/setup/options', {})
        app.post('/api/prefs', {'ai_chat_names': False})  # one on its own: the question is about the others
        ask = app.get('/api/sessions')['optional']['ask']
        self.assertEqual(ask, [k for k in KEYS if self.ON[k] and k != 'ai_chat_names'])
        self.assertNotIn(options.ANSWERED, self.raw(state))
        for k in ask:
            app.post('/api/prefs', {k: False})
        app.post('/api/prefs', {'ai_chat_names': True})
        self.assertNotIn('optional', app.get('/api/sessions'), 'they were all off, so this one was chosen')

    def test_an_old_server_with_them_all_off_is_not_asked_later(self):
        state = Path(mkdtemp())
        (state / 'prefs.json').write_text(json.dumps({'setup_shared_context': True, 'migrations': list(options.MIGRATIONS), 'options_seen': list(options.SETUP_KEYS)}))
        app = app_at(state)
        self.assertNotIn('optional', app.get('/api/sessions'))
        app.post('/api/prefs', {'ai_ask_cards': True})
        self.assertNotIn('optional', app_at(state).get('/api/sessions'))

    def test_a_new_setting_is_mentioned_once_after_the_question(self):
        extra = ('ai_new_thing', 'ai', 'New thing', 'Does it.', 'It goes to Claude.', options.PLAN, 'When off, nothing.')
        with mock.patch.multiple(options, OPTIONS=options.OPTIONS + (extra,), SETUP=options.SETUP + (extra,),
                                 KEYS=options.KEYS + ('ai_new_thing',), SETUP_KEYS=options.SETUP_KEYS + ('ai_new_thing',)):
            state = self.old()
            app = app_at(state)
            self.assertEqual(app.get('/api/sessions')['optional']['new'], [], 'one thing at a time')
            d = app.post('/api/setup/options/answer', {'answer': 'keep'})
            self.assertEqual(app.get('/api/sessions')['optional'], {'ask': [], 'new': ['ai_new_thing']})
            self.assertIn("New thing. It's off. You can change it in ", d['news']['text'])
            app.post('/api/setup/options', {})
            self.assertNotIn('optional', app_at(state).get('/api/sessions'))


class AutoOffTest(unittest.TestCase):
    make = ta.AutoServer.make  # the helper only, not its tests

    def test_with_claude_picks_off_the_rules_pick_and_nothing_is_sent(self):
        app = self.make()
        app.post('/api/prefs', {'ai_auto_machine': False})
        r = app.post('/api/route', {'prompt': 'Fix the switchboard iOS widget', 'folder': ''})
        self.assertEqual((r['by'], r['ai']), ('rules', False))
        self.assertEqual(r['machine'], 'desk')  # the one with Xcode
        self.assertEqual(self.f.verbs('ask'), [])

    def test_with_claude_picks_on_claude_picks(self):
        app = self.make()
        r = app.post('/api/route', {'prompt': 'Fix the switchboard iOS widget', 'folder': ''})
        self.assertEqual(r['by'], 'claude')
        self.assertNotIn('ai', r)


class AgentOptionsTest(RpcBase):
    def no_claude(self, *a, **kw):
        raise AssertionError('Claude must not be asked while the setting is off')

    def test_off_until_the_server_says(self):
        self.assertFalse(any(self.sb.option(k) for k in KEYS))
        sb_options(self.sb, ai_chat_names=True)
        self.assertTrue(self.sb.option('ai_chat_names'))
        self.sb.remember_identity({'options': {'ai_chat_names': 'yes'}})  # only true counts
        self.assertFalse(self.sb.option('ai_chat_names'))

    def test_what_nobody_chose_stays_as_it_is(self):
        self.sb.remember_identity({'options': {'ai_ask_cards': True, 'setup_explore_agent': True, 'acp_chats': True}, 'compact_at': 400000})
        self.sb.remember_identity({'options': {}, 'options_part': True})
        self.sb.remember_identity({'options': {'ai_chat_names': True, 'ai_ask_cards': False}, 'options_part': True})
        conf = self.sb.agent_conf()
        self.assertEqual({k for k, v in conf['options'].items() if v}, {'ai_chat_names', 'setup_explore_agent', 'acp_chats'})
        self.assertEqual(conf['compact_at'], 400000)
        self.sb.remember_identity({'options': {}, 'options_part': True, 'compact_at': 500000})
        self.assertEqual(self.sb.agent_conf()['compact_at'], 500000)
        self.sb.remember_identity({'options': {'ai_chat_names': True}})  # all of them, as an older server says it
        self.assertEqual({k for k, v in self.sb.agent_conf()['options'].items() if v}, {'ai_chat_names'})

    def test_names_fall_back_to_the_first_words(self):
        self.sb.run_claude_opus = self.no_claude
        self.assertEqual(self.sb.prompt_title('please fix the login page'), 'Fix the login page')
        sb_options(self.sb, ai_chat_names=True)
        self.sb.run_claude_opus = lambda *a, **kw: 'Login page fix'
        self.assertEqual(self.sb.prompt_title('please fix the login page'), 'Login page fix')

    def test_ask_cards_show_the_needs_text_and_start_no_pass(self):
        rows = [user('2026-10-01T00:00:00Z', 'plan it'), assistant('2026-10-01T00:00:05Z', 'Option 1 or option 2?')]
        path = write_transcript(self.cdir / 'projects' / 'p1', rows, name=f'{SID_A}.jsonl')
        os.utime(path, (RPC_NOW - 60, RPC_NOW - 60))
        spawned = []
        self.sb.spawn_ask = lambda *x: spawned.append(x)
        self.sb.run_claude_opus = self.no_claude
        a = self.sb.session_ask(SID_A, Path(path), RPC_NOW - 60, None, 'Pick a layout', RPC_NOW)
        self.assertEqual((a['kind'], a['summary']), ('open', 'Pick a layout'))
        self.assertEqual(spawned, [])
        a = self.sb.build_ask(path, SID_A, None)  # a detached pass already queued when the setting went off
        self.assertEqual(a['kind'], 'open')
        sb_options(self.sb, ai_ask_cards=True)
        self.sb.session_ask(SID_A, Path(path), RPC_NOW - 30, None, 'Pick a layout', RPC_NOW)
        self.assertEqual(len(spawned), 1)


if __name__ == '__main__':
    unittest.main()
