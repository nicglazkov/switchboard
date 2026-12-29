"""Auto machine: what each machine can do (caps), the rules, Claude's pick through the ask verb, and New session on Auto."""
import json, os, socket, sys, tempfile, threading, time, unittest
from pathlib import Path
from tempfile import mkdtemp
from unittest import mock
from tests.helpers import fresh_sb
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'server'))
import features, fleet, server  # noqa: E402
from tests.test_server import MACH  # noqa: E402

NEW = 'cc' * 4 + '-1111-2222-3333-444444444444'


def caps(os_='mac', **tools):
    t = {'xcode': None, 'ios_sim': False, 'iphone': 'none', 'android_sdk': None, 'adb_devices': None, 'emulator': False, 'java': None,
         'rust': None, 'node': None, 'python': '3.12', 'go': None, 'docker': None, 'dotnet': None, 'msvc': None, 'cuda': None, 'tailscale': True}
    t.update(tools)
    return {'os': os_, 'arch': 'arm64', 'cpu': 'x', 'cores': 8, 'ram_gb': 64, 'ram_free_gb': 20.0, 'disk_free_gb': 100, 'gpu': None,
            'tools': t, 'repos': []}


DESK = dict(caps('mac', xcode='26.3', iphone='paired'), repos=['switchboard', 'tools/video-notes'], ram_free_gb=12.5)
PC = dict(caps('windows', android_sdk='37', adb_devices=1, cuda='13.2', msvc='2022', docker='29'), gpu='NVIDIA GeForce RTX 5070',
          repos=['garden-app'], ram_free_gb=44.0)


class Rules(unittest.TestCase):
    C = [('desk', 'Desk', DESK), ('tower', 'Tower', PC)]

    def pick(self, prompt, folder='', cands=None):
        return features.rules_pick(cands or self.C, prompt, folder)

    def test_local_edits_require_comparable_revisions(self):
        one = dict(machine='a', git=True, known=True, dirty=True, commit='123', branch='topic')
        two = dict(one, machine='b', dirty=False)
        self.assertEqual(features.changed_copy([one, two]), 'a')
        for other in ({}, dict(two, dirty=True), dict(two, known=False), dict(two, commit='456')):
            self.assertIsNone(features.changed_copy([one, other]))

    def test_recent_project_chat_then_processor_break_ties(self):
        same = [('a', 'A', caps()), ('b', 'B', caps())]
        same[0][2]['cores'] = 2
        self.assertEqual(features.rules_pick(same, 'notes')[0], 'b')
        pick = features.rules_pick(same, 'notes', 'notes', recent={'a': 9, 'b': 3})
        self.assertEqual(pick[0], 'a')
        self.assertIn('recent chat', pick[2])

    def test_keywords_send_work_where_the_tools_are(self):
        self.assertEqual(self.pick('Fix the SwiftUI layout in the iOS app')[0], 'desk')
        self.assertEqual(self.pick('Build the APK with gradle')[0], 'tower')
        self.assertEqual(self.pick('train a small model on the GPU')[0], 'tower')
        self.assertEqual(self.pick('Fix the Windows installer (MSVC)')[0], 'tower')

    def test_the_why_names_what_decided_it(self):
        self.assertEqual(self.pick('Fix the iOS app')[2], 'Has Xcode 26.')
        self.assertEqual(self.pick('Build the android app')[2], 'Has the Android SDK and a phone connected.')
        self.assertEqual(self.pick('pytorch training run')[2], 'Has CUDA 13.2 on the RTX 5070.')
        on = dict(DESK, tools=dict(DESK['tools'], iphone='connected'))
        self.assertEqual(self.pick('Run it on my iPhone', cands=[('desk', 'Desk', on), ('tower', 'Tower', PC)])[2],
                         'Has Xcode 26 and your iPhone connected.')

    def test_no_keyword_means_most_free_memory(self):
        name, folder, why = self.pick('Summarize the meeting notes')
        self.assertEqual((name, folder), ('tower', ''))
        self.assertEqual(why, 'Most free memory right now (44 GB).')

    def test_a_named_repo_wins_over_memory(self):
        name, folder, why = self.pick('Look at the switchboard server logs')
        self.assertEqual((name, folder, why), ('desk', 'switchboard', 'Has switchboard checked out.'))
        self.assertEqual(self.pick('fix video-notes search')[:2], ('desk', 'tools/video-notes'))
        self.assertEqual(self.pick('anything', folder='garden-app')[:2], ('tower', 'garden-app'))

    def test_a_need_nobody_has_says_so(self):
        name, _, why = self.pick('Fix the iOS app', cands=[('tower', 'Tower', PC)])
        self.assertEqual(name, 'tower')
        self.assertEqual(why, 'No online computer has Xcode, so this is a fallback.')

    def test_words_inside_other_words_do_not_count(self):
        self.assertEqual(self.pick('Restrain the logging, it is too verbose')[0], 'tower')  # "train" inside "Restrain"
        self.assertEqual(self.pick('Fix the bios settings page')[0], 'tower')  # "ios" inside "bios"
        self.assertEqual(self.pick('Fix the bios settings page')[2], 'Most free memory right now (44 GB).')

    def test_can_line(self):
        self.assertEqual(features.can_line(DESK), 'iOS')
        self.assertEqual(features.can_line(PC), 'Android SDK + phone, CUDA (RTX 5070), Docker, Visual Studio')
        self.assertEqual(features.can_line(caps('linux')), 'General work')
        self.assertIsNone(features.can_line(None))

    def test_claude_answers_are_parsed_and_cleaned(self):
        d = features.parse_pick('```json\n{"machine": "desk", "folder": "", "why": "has Xcode \u2014 and the repo"}\n```')
        self.assertEqual(d['machine'], 'desk')
        self.assertEqual(features.clean_why(d['why']), 'Has Xcode, and the repo.')
        with self.assertRaises(ValueError):
            features.parse_pick('I would pick the Desk.')


class Fake:
    """Two machines that answer caps, ask, start and job."""
    def __init__(self):
        self.calls, self.lock = [], threading.Lock()
        self.caps = {'desk': DESK, 'tower': PC}
        self.answer = {'machine': 'desk', 'folder': 'switchboard', 'why': 'It has Xcode 26 and the switchboard repo'}
        self.ask_ok, self.launcher, self.down = True, True, set()

    def __call__(self, target, req, timeout):
        name = 'desk' if target == 'me@x' else 'tower'
        v = req['verb']
        with self.lock:
            self.calls.append((name, req))
        if name in self.down:
            raise OSError('ssh: connect to host x port 22: No route to host')
        if v == 'list':
            return {'ok': True, 'sessions': [], 'accounts': [{'id': 'default', 'signed_in': True}], 'limits': None, 'launcher': {'alive': self.launcher} if name == 'desk' else {'alive': None}}
        if v == 'caps':
            return {'ok': True, 'caps': self.caps[name]} if self.caps.get(name) else {'ok': False, 'error': "unknown verb 'caps'"}
        if v == 'ask':
            if not self.ask_ok:
                return {'ok': False, 'error': "Claude didn't answer: claude -p failed rc=1"}
            return {'ok': True, 'text': 'Here you go:\n' + json.dumps(self.answer), 'ms': 2100}
        if v == 'start':
            return {'ok': True, 'job': '0123456789ab'}
        if v == 'mkdir':
            return {'ok': True, 'folder': req['folder']}
        if v == 'job':
            return {'ok': True, 'state': 'done', 'sid': NEW, 'url': 'https://claude.ai/code/session_NEW', 'name': 'Fix it (new, web)'}
        return {'ok': True}

    def verbs(self, verb):
        return [(n, r) for n, r in self.calls if r['verb'] == verb]


class AutoServer(unittest.TestCase):
    def make(self, on=('desk', 'tower'), fake=None):
        self.f = fake or Fake()
        self.state, self.cfg = Path(mkdtemp()), Path(mkdtemp())
        if on is not None:
            (self.cfg / 'caps.json').write_text(json.dumps({n: True for n in on}))
        self.pushes = []
        app = server.App(fleet.Fleet(MACH, self.f), state_dir=self.state, web_dir=self.state, sleep=lambda s: None, poll_every=0,
                         retry_waits=(0, 0), cfg_dir=self.cfg, pusher=lambda *a: self.pushes.append(a[:3]))
        app._refresh_soon = lambda *a, **k: None
        app.post('/api/prefs', {'ai_auto_machine': True})  # Claude picks are opt-in; these tests cover them
        app.fleet.poll()
        app.feat.auto.refresh(app.fleet.snapshot()['machines'], wait=5)
        self.app = app
        return app

    def wait(self, jid):
        for _ in range(300):
            if self.app.jobs[jid]['state'] in ('done', 'error'):
                return self.app.jobs[jid]
            time.sleep(0.01)
        self.fail(f'job stuck: {self.app.jobs[jid]}')

    def test_auto_losing_its_place_is_a_definite_refusal(self):
        app = self.make()
        plan = dict(req=dict(verb='start'), auto=dict(dispatch='d-test'))
        with mock.patch.object(app, '_set'), mock.patch.object(app.feat.later, 'places', return_value=None):
            with self.assertRaises(server.HttpError) as failure:
                app.feat.auto.resolve_job('job', dict(plan=plan))
        self.assertEqual(failure.exception.code, 502)
        self.assertFalse(failure.exception.maybe_delivered)

    def test_refresh_can_retry_if_thread_start_fails(self):
        from unittest.mock import patch
        auto = self.make().feat.auto
        with patch.object(features.threading.Thread, 'start', side_effect=RuntimeError()), self.assertRaises(RuntimeError):
            auto.refresh([dict(name='desk', online=True)], force=True)
        self.assertNotIn('desk', auto.busy)

    def test_replaced_capabilities_preserve_exclusions_at_same_timestamp(self):
        auto = self.make().feat.auto
        self.assertIn('desk', auto.enabled())
        path = auto.cfg_file
        st = path.stat()
        replacement = path.with_suffix('.new')
        replacement.write_text(json.dumps({'desk': False, 'tower': True}))
        os.utime(replacement, ns=(st.st_atime_ns, st.st_mtime_ns))
        replacement.replace(path)
        self.assertEqual(auto.enabled(), {'tower': True})

    def test_locked_capabilities_do_not_enable_a_computer(self):
        from unittest.mock import patch
        auto = self.make().feat.auto
        auto._cfg = (None, {})
        with patch.object(features.durable, 'shut', return_value=True):
            self.assertFalse(auto.enabled())
        self.assertTrue(auto.enabled()['desk'])
        self.assertEqual(features.cap_setting({'off': [[], 'cuda']})['off'], ['cuda'])

    def test_unknown_sign_in_stays_a_choice_and_a_known_missing_one_does_not(self):
        auto = self.make().feat.auto
        self.assertTrue(auto._agent_ok({'accounts': [{'id': 'default'}]}))
        self.assertTrue(auto._agent_ok({}))
        self.assertFalse(auto._agent_ok({'agent_setup': {'claude': {'here': False}}}))
        self.assertFalse(auto._agent_ok({'agent_setup': {'claude': {'here': True, 'signed_in': False}}}))
        m = {'accounts': [{'id': 'work', 'signed_in': True}, {'id': 'default', 'signed_in': False}]}
        self.assertFalse(auto._agent_ok(m, 'claude', 'default'))
        self.assertFalse(auto._agent_ok(m, 'claude'))
        self.assertTrue(auto._agent_ok(m, 'claude', 'work'))

    def test_voice_checks_the_chats_codex_account_even_when_default_signed_out(self):
        from voice import Voice
        app = self.make()
        voice = Voice(app)
        setup = dict(here=True, signed_in=False, state='signed_out')
        chat = dict(sid=NEW, title='Work', agent='codex', account='work', status='idle')
        machine = dict(name='desk', online=True, features=['codex'], sessions=[chat],
                       agent_setup=dict(codex=setup), accounts=[
                           dict(id='codex-default', agent='codex', signed_in=False),
                           dict(id='work', agent='codex', signed_in=True)])
        with mock.patch.object(app.fleet, 'snapshot', return_value=dict(machines=[machine])):
            def reason():
                return voice.unavailable(dict(chat=voice.identity(voice.chats()[0])))
            self.assertEqual(reason(), '')
            setup['here'] = False
            self.assertIn('isn’t installed', reason())
            setup['here'] = True
            chat['account'] = 'codex-default'
            self.assertIn('sign-in', reason())
            chat['account'] = 'unknown'
            self.assertIn('doesn’t list', reason())
            setup.update(signed_in=True, state='ready')
            machine['accounts'][0]['signed_in'] = True
            machine['accounts'][1]['signed_in'] = False
            chat['account'] = 'work'
            self.assertIn('selected Codex account’s sign-in', reason())
            machine['accounts'][1]['installed'] = False
            self.assertIn('isn’t installed', reason())

    def test_partial_reports_are_not_negative_reports(self):
        auto = self.make().feat.auto
        m = {'features': ['codex'], 'agent_setup': {'codex': {'here': True}}}
        self.assertTrue(auto._agent_ok(m, 'codex'))
        m['agent_setup']['codex']['signed_in'] = False
        self.assertFalse(auto._agent_ok(m, 'codex'))
        with mock.patch.object(auto, 'detected', return_value=None):
            self.assertEqual(auto.route('run xcodebuild', only=['desk'], rules_only=True)['machine'], 'desk')
        self.assertTrue(features.need_unknown({'tools': {'cuda': 'unknown'}}, 'cuda'))
        self.assertFalse(features.has_need({'tools': {'cuda': 'unknown'}}, 'cuda'))
        self.assertFalse(features.need_unknown(features.apply_setting({}, {'off': ['cuda']}), 'cuda'))
        partial = ('a', 'A', {'tools': {}})
        absent = ('b', 'B', {'tools': {'xcode': None}})
        known = ('c', 'C', DESK)
        self.assertEqual(features.route_tools([partial, absent, known], 'xcodebuild')[0], [partial, known])

    def test_chrome_does_not_bypass_auto_exclusions(self):
        app = self.make(on=('tower',))
        pick = app.feat.auto.route('notes', rules_only=True, chrome=True, chrome_machine='desk')
        self.assertEqual(pick['machine'], 'tower')
        self.assertTrue(any(r['machine'] == 'desk' and 'off' in r['why'] for r in pick['alternatives']))

    def test_chrome_choice_still_explains_other_computers(self):
        auto = self.make().feat.auto
        pick = auto.route('notes', rules_only=True, chrome=True, chrome_machine='desk')
        self.assertEqual((pick['machine'], pick['by']), ('desk', 'chrome'))
        self.assertIn('tower', [r['machine'] for r in pick['alternatives']])

    def test_auto_compares_only_statuses_for_the_requested_copy(self):
        app = self.make()
        projects = app.feat.projects
        projects.seen = {m: {'folders': [{'folder': 'app', 'key': 'r:example', 'git': True}]} for m in ('desk', 'tower')}
        projects._map = None
        snap = {'machines': [dict(name=n, features=['workspace_snap']) for n, _, _ in Rules.C]}
        folder = 'other'
        def status(name, req, timeout):
            return dict(ok=True, known=True, git=True, dirty=name == 'desk', commit='c', folder=folder)
        auto = app.feat.auto
        with mock.patch.object(auto, '_cands', return_value=(Rules.C, snap)), mock.patch.object(app, '_call', side_effect=status):
            self.assertNotIn('local edits', auto.route('notes', 'app', rules_only=True)['why'])
            folder = 'app'
            self.assertIn('local edits', auto.route('notes', 'app', rules_only=True)['why'])

    def test_project_rule_constrains_auto_without_changing_the_account(self):
        app = self.make()
        p = app.feat.projects
        p.seen = {m: {'folders': [{'folder': folder, 'key': 'r:example', 'git': True}]}
                  for m, folder in [('desk', 'switchboard'), ('tower', 'garden-app')]}
        p._map = None
        project = p.project_of('desk', 'switchboard')
        rule = {'op': 'auto', 'project': project}
        change = dict(rule, machine='desk', folder='switchboard')
        with self.assertRaises(server.HttpError) as refused:
            app.post('/api/projects', change)
        self.assertEqual(refused.exception.code, 403)
        app.post('/api/projects', change, 'SwitchboardDesktop/1')
        pick = app.feat.auto.route('notes', 'garden-app')
        self.assertEqual((pick['machine'], pick['folder'], pick['create']), ('desk', 'switchboard', False))
        for args in ({'only': ['tower']}, {'account': 'missing'}):
            with self.assertRaises(server.HttpError):
                app.feat.auto.route('notes', 'garden-app', **args)
        with self.assertRaises(server.HttpError):
            app.feat.auto.route('requires CUDA', 'garden-app')
        self.f.ask_ok = False
        preview = app.post('/api/route', dict(prompt='notes', folder='garden-app', rules=True))
        job = app.post('/api/new', dict(machine='auto', folder='garden-app', prompt='notes'))
        done = self.wait(job['job'])
        self.assertEqual((done['state'], done['machine']), ('done', preview['machine']))
        (where, start), = self.f.verbs('start')
        self.assertEqual((where, start['folder']), ('desk', 'switchboard'))
        app.post('/api/projects', rule, 'SwitchboardDesktop/1')
        self.assertIsNone(p.auto_copy('garden-app'))

    def test_caps_are_opt_in_per_machine(self):
        app = self.make(on=('tower',))
        self.assertEqual(app.get('/api/caps'), {'desk': None, 'tower': PC})
        snap = {m['name']: m for m in app.sessions()['machines']}
        self.assertIsNone(snap['desk']['caps'])
        self.assertIsNone(snap['desk']['can'])
        self.assertEqual(snap['tower']['can'], 'Android SDK + phone, CUDA (RTX 5070), Docker, Visual Studio')
        self.assertEqual([n for n, _ in self.f.verbs('caps')], ['tower'])  # never asked the Desk

    def test_no_file_means_auto_is_off(self):
        app = self.make(on=None)
        self.assertEqual(app.get('/api/caps'), {'desk': None, 'tower': None})
        with self.assertRaises(server.HttpError) as e:
            app.post('/api/route', {'prompt': 'x', 'rules': True})
        self.assertIn('Auto is off', str(e.exception))
        with self.assertRaises(server.HttpError):
            app.post('/api/new', {'machine': 'auto', 'prompt': 'x'})

    def test_turning_one_on_takes_effect_without_a_restart(self):
        app = self.make(on=())
        self.assertEqual(app.get('/api/caps')['desk'], None)
        (self.cfg / 'caps.json').write_text(json.dumps({'desk': True}))
        import os
        os.utime(self.cfg / 'caps.json', (time.time() + 5, time.time() + 5))
        app.feat.auto.refresh(app.fleet.snapshot()['machines'], wait=5)
        self.assertEqual(app.get('/api/caps')['desk'], DESK)

    def test_settings_are_read_once_per_machine_list(self):
        app = self.make()
        auto = app.feat.auto
        with mock.patch.object(auto, 'settings', wraps=auto.settings) as settings, \
                mock.patch.object(app, 'prefs', wraps=app.prefs) as prefs:
            self.assertGreater(len(app.machines_view()['machines']), 1)
            settings.assert_called_once_with()
            prefs.assert_called_once_with()

    def check_no_fetch(self, app):
        with mock.patch.object(app.feat.auto, 'fetch', wraps=app.feat.auto.fetch) as fetch:
            refresh = app.feat.auto.refresh
            with mock.patch.object(app.feat.auto, 'refresh', side_effect=lambda rows: refresh(rows, wait=5)) as poll:
                app.feat.after_poll()
                poll.assert_called_once()
            fetch.assert_not_called()

    def test_caps_are_asked_again_only_when_old(self):
        app = self.make()
        n = len(self.f.verbs('caps'))
        self.check_no_fetch(app)
        self.assertEqual(len(self.f.verbs('caps')), n)

    def test_an_old_agent_without_caps_is_retried_later_not_every_poll(self):
        f = Fake()
        f.caps['desk'] = None
        app = self.make(fake=f)
        self.assertIsNone(app.get('/api/caps')['desk'])
        n = len(f.verbs('caps'))
        self.check_no_fetch(app)
        self.assertEqual(len(f.verbs('caps')), n)

    def test_preview_is_rules_only(self):
        app = self.make()
        r = app.post('/api/route', {'prompt': 'Fix the iOS widget', 'rules': True})
        self.assertEqual((r['machine'], r['label'], r['why'], r['by']), ('desk', 'Desk', 'Has Xcode 26.', 'rules'))
        self.assertEqual(self.f.verbs('ask'), [])

    def test_wrong_tool_cannot_win_even_with_claude(self):
        app = self.make()
        self.f.answer = {'machine': 'tower', 'why': 'more room'}
        r = app.post('/api/route', {'prompt': 'Run xcodebuild for the iOS target'})
        self.assertEqual((r['machine'], r['by']), ('desk', 'rules'))
        self.assertIn('Xcode', r['alternatives'][0]['why'])
        self.f.down.add('desk')
        app.fleet.poll()
        with self.assertRaises(server.HttpError) as caught:
            app.post('/api/route', {'prompt': 'Run xcodebuild', 'rules': True})
        self.assertIn('Offline', str(caught.exception))

    def test_claude_picks_on_the_pc_first(self):
        app = self.make()
        r = app.post('/api/route', {'prompt': 'Fix the switchboard iOS widget', 'folder': ''})
        self.assertEqual((r['machine'], r['folder'], r['by']), ('desk', 'switchboard', 'claude'))
        self.assertEqual(r['why'], 'It has Xcode 26 and the switchboard repo.')
        (asker, req), = self.f.verbs('ask')
        self.assertEqual(asker, 'tower')  # a PC runs claude over SSH; a Mac needs its launcher
        self.assertIn('"name":"desk"', req['prompt'])
        self.assertIn('Fix the switchboard iOS widget', req['prompt'])
        self.assertIn('JSON', req['system'])

    def test_a_mac_asks_only_with_its_launcher_up(self):
        app = self.make()
        self.f.down.add('tower')
        app.fleet.poll()
        self.f.launcher = False
        app.fleet.poll()
        r = app.post('/api/route', {'prompt': 'Fix the iOS widget'})
        self.assertEqual(r['by'], 'rules')
        self.assertEqual(self.f.verbs('ask'), [])
        self.f.launcher = True
        app.fleet.poll()
        r = app.post('/api/route', {'prompt': 'Fix the iOS widget'})
        self.assertEqual((r['by'], self.f.verbs('ask')[0][0]), ('claude', 'desk'))

    def test_claude_failing_falls_back_to_the_rules(self):
        app = self.make()
        self.f.ask_ok = False
        r = app.post('/api/route', {'prompt': 'pytorch training'})
        self.assertEqual((r['machine'], r['by']), ('tower', 'rules'))
        self.assertIn('rc=1', r['fallback'])

    def test_a_made_up_machine_falls_back_and_a_label_is_understood(self):
        app = self.make()
        self.f.answer = {'machine': 'MacStudio', 'why': 'x'}
        self.assertEqual(app.post('/api/route', {'prompt': 'notes'})['by'], 'rules')
        self.f.answer = {'machine': 'Tower', 'why': 'most memory'}
        r = app.post('/api/route', {'prompt': 'notes'})
        self.assertEqual((r['machine'], r['by'], r['why']), ('tower', 'claude', 'Most memory.'))

    def test_a_typed_folder_is_kept_and_made_when_new(self):
        app = self.make()
        self.f.answer = {'machine': 'tower', 'folder': 'garden-app', 'why': 'x'}
        r = app.post('/api/route', {'prompt': 'notes', 'folder': 'scratch'})
        self.assertEqual((r['folder'], r['create']), ('scratch', True))
        r = app.post('/api/route', {'prompt': 'notes', 'folder': 'GARDEN-APP'})
        self.assertEqual((r['folder'], r['create']), ('garden-app', False))
        self.f.answer = {'machine': 'tower', 'folder': '../../etc', 'why': 'x'}
        r = app.post('/api/route', {'prompt': 'notes'})
        self.assertEqual((r['folder'], r['create']), ('', False))  # only a repo that machine listed

    def test_offline_hint_respects_allowed_computers_and_account(self):
        auto = self.make().feat.auto
        snap = {'machines': [dict(name=n, online=False, accounts=[{'id': 'default', 'signed_in': True}])
                             for n in ('desk', 'tower')]}
        with mock.patch.object(auto, 'caps', return_value={'os': 'mac'}):
            self.assertEqual(auto.unavailable(snap, 'claude', None, {'desk'}).extra['offline'], ['desk'])
            self.assertNotIn('offline', auto.unavailable(snap, 'claude', 'missing', None).extra)
            self.assertNotIn('offline', auto.unavailable(snap, 'claude', None, None, 'run nvcc').extra)
            snap['machines'][0]['online'] = None
            self.assertNotIn('offline', auto.unavailable(snap, 'claude', None, {'desk'}).extra)

    def test_offline_machines_are_not_picked(self):
        app = self.make()
        self.f.down.add('tower')
        app.fleet.poll()
        r = app.post('/api/route', {'prompt': 'pytorch training', 'rules': True})
        self.assertEqual(r['machine'], 'desk')
        self.assertEqual(r['why'], 'No online computer has CUDA, so this is a fallback.')

    def test_preview_and_launch_with_offline_favorite(self):
        app = self.make()
        self.f.ask_ok = False
        self.f.down.add('tower')
        app.fleet.poll()
        prompt = 'pytorch training'
        preview = app.post('/api/route', {'prompt': prompt, 'rules': True})
        self.assertEqual(preview['machine'], 'desk')
        self.assertIn('No online computer has CUDA', preview['why'])
        self.assertFalse(self.f.verbs('start'))
        request = app.post('/api/new', {'machine': 'auto', 'prompt': prompt, 'folder': ''})
        done = self.wait(request['job'])
        self.assertEqual((done['state'], done['machine']), ('done', preview['machine']))
        self.assertIn('CUDA', done['picked'])
        (where, start), = self.f.verbs('start')
        self.assertEqual((where, start['prompt']), ('desk', prompt))

    def test_new_session_on_auto(self):
        app = self.make()
        r = app.post('/api/new', {'machine': 'auto', 'prompt': 'Fix the switchboard iOS widget', 'folder': ''})
        self.assertEqual(r['machine'], 'server')
        j = self.wait(r['job'])
        self.assertEqual(j['state'], 'done')
        self.assertEqual(j['machine'], 'desk')
        self.assertEqual(j['picked'], 'Auto picked Desk. It has Xcode 26 and the switchboard repo.')
        (where, start), = self.f.verbs('start')
        self.assertEqual((where, start['folder'], start['prompt']), ('desk', 'switchboard', 'Fix the switchboard iOS widget'))
        view = app.job('server', r['job'])
        self.assertEqual((view['machine'], view['label'], view['by']), ('desk', 'Desk', 'claude'))
        self.assertEqual(view['picked'], j['picked'])

    def test_new_session_on_auto_with_a_new_folder(self):
        app = self.make()
        self.f.ask_ok = False
        r = app.post('/api/new', {'machine': 'auto', 'prompt': 'pytorch training', 'folder': 'runs'})
        j = self.wait(r['job'])
        self.assertEqual((j['state'], j['machine'], j['by']), ('done', 'tower', 'rules'))
        self.assertEqual([r['folder'] for _, r in self.f.verbs('mkdir')], ['runs'])

    def test_new_session_on_auto_with_flags(self):
        app = self.make()
        for n in ('desk', 'tower'):
            app.fleet.state[n].update(features=['flags', 'places'], models={'perms': ['acceptEdits', 'manual', 'plan']})
        r = app.post('/api/new', {'machine': 'auto', 'prompt': 'Fix the switchboard iOS widget', 'folder': '',
                                  'flags': [['--permission-mode', 'default'], ['--verbose']]})
        j = self.wait(r['job'])
        self.assertEqual((j['state'], j.get('error'), j['machine']), ('done', None, 'desk'))
        (where, start), = self.f.verbs('start')
        # "Asks first" goes by the name the picked machine's Claude Code takes
        self.assertEqual((where, start['flags']), ('desk', [['--permission-mode', 'manual'], ['--verbose']]))

    def test_auto_with_nothing_online_says_so_at_once(self):
        app = self.make()
        self.f.down.update({'desk', 'tower'})
        app.fleet.poll()
        with self.assertRaises(server.HttpError) as e:
            app.post('/api/new', {'machine': 'auto', 'prompt': 'x'})
        self.assertEqual(str(e.exception), 'No computer Auto can use is online right now.')

    def test_an_auto_job_that_cannot_pick_fails_with_the_reason(self):
        app = self.make()
        real, calls = app.feat.auto.candidates, []

        def gone():  # online when the tap is taken, gone a moment later when the job runs
            calls.append(1)
            return real() if len(calls) == 1 else ([], real()[1])
        app.feat.auto.candidates = gone
        r = app.post('/api/new', {'machine': 'auto', 'prompt': 'x'})
        j = self.wait(r['job'])
        self.assertEqual((j['state'], j['machine']), ('error', 'auto'))
        self.assertEqual(j['error'], 'No available computer has this agent and account ready. Check sign-in and Auto settings.')
        self.assertEqual(self.f.verbs('start'), [])


class CapsProbe(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp()
        self.sb = fresh_sb(self.tmp)

    def test_shape_and_speed_here(self):
        t0 = time.monotonic()
        c = self.sb.probe_caps(self.tmp)
        self.assertLess(time.monotonic() - t0, 4.0)
        for k in ('os', 'arch', 'cpu', 'cores', 'ram_gb', 'ram_free_gb', 'disk_free_gb', 'gpu', 'tools', 'repos'):
            self.assertIn(k, c)
        self.assertEqual(set(c['tools']), {'xcode', 'ios_sim', 'iphone', 'android_sdk', 'adb_devices', 'emulator', 'java', 'rust', 'node',
                                           'python', 'go', 'docker', 'dotnet', 'msvc', 'cuda', 'tailscale'})
        self.assertIn(c['tools']['iphone'], ('connected', 'paired', 'none'))
        self.assertIsInstance(c['cores'], int)
        json.dumps(c)

    @unittest.skipIf(os.name == 'nt', "only a Mac has them, at paths Windows doesn't have")
    def test_apples_stand_ins_are_never_run(self):
        # macOS always has /usr/bin/python3 and git. Without the command line tools they only open an installer window.
        sb, ran, tools = self.sb, [], Path(self.tmp) / 'CommandLineTools'
        found = {'python3': '/usr/bin/python3', 'git': '/usr/bin/git'}
        (Path(self.tmp) / '.git').mkdir()  # finding a project's folder runs no git at all

        def out(argv, timeout=None):
            ran.append(argv[0])
            return str(tools) if argv == ['/usr/bin/xcode-select', '-p'] else 'Python 3.9.6'

        with mock.patch.object(sb, 'IS_WIN', False), mock.patch.object(sb.sys, 'platform', 'darwin'), \
                mock.patch.object(sb, '_which', found.get), mock.patch.object(sb, '_out', out), \
                mock.patch.object(sb, 'paths', lambda: {'state': Path(self.tmp)}):
            self.assertIsNone(sb._python())
            self.assertIsNone(sb._git_exe())
            self.assertTrue(sb._git_top(self.tmp))
            self.assertEqual(set(ran), {'/usr/bin/xcode-select'})
            # Exercise the first list, a manual refresh and the first list after cache expiry.
            with mock.patch.object(sb, 'machine_root', return_value=Path(self.tmp)), \
                    mock.patch.object(sb, 'live_caps', side_effect=lambda caps: caps), \
                    mock.patch.object(sb, '_computer_use', return_value=None), \
                    mock.patch.object(sb, '_chrome', return_value=None), \
                    mock.patch.object(sb, '_iphone', return_value='none'), \
                    mock.patch.object(sb, '_ios_sim', return_value=False):
                for now, force in ((1, False), (2, True), (3 + sb.CAPS_TTL, False)):
                    ran.clear()
                    caps = sb.machine_caps(now, force=force)
                    self.assertEqual(caps['measured'], now)
                    self.assertIsNone(caps['tools']['python'])
                    self.assertIn('/usr/bin/xcode-select', ran)
                    self.assertTrue(set(ran).isdisjoint(set(found) | set(found.values())), ran)
            tools.mkdir()  # installed since: it is real now
            self.assertEqual(sb._python(), '3.9')
            self.assertEqual(sb._git_exe(), '/usr/bin/git')
            tools.rmdir()
            found['python3'] = '/opt/homebrew/bin/python3'
            self.assertEqual(sb._python(), '3.9')

    def test_repos_two_levels_down_newest_first(self):
        root = Path(self.tmp) / 'root'
        for rel in ('a', 'grp/b', 'grp/c/d', 'node_modules/x', '.hidden'):
            (root / rel / '.git').mkdir(parents=True)
        self.assertEqual(sorted(self.sb._repos(root)), ['a', 'grp/b'])  # not hidden ones, not node_modules, not three down

    def test_cached_six_hours_with_live_bits_fresh(self):
        sb = self.sb
        calls = []
        sb.probe_caps = lambda root=None: calls.append(1) or {'tools': {'xcode': None, 'android_sdk': None, 'iphone': 'none'}, 'repos': [],
                                                               'computer_use': None}
        sb._ram = lambda: (64, 33.3)
        a = sb.machine_caps(1000.0)
        b = sb.machine_caps(1000.0 + 5 * 3600)
        self.assertEqual(len(calls), 1)
        self.assertEqual((a['measured'], b['measured'], b['ram_free_gb']), (1000.0, 1000.0, 33.3))
        sb.machine_caps(1000.0 + 7 * 3600)
        self.assertEqual(len(calls), 2)
        sb.machine_caps(1000.0 + 7 * 3600, force=True)
        self.assertEqual(len(calls), 3)
        old = sb._jget(sb.paths()['state'] / 'caps.json')
        old['caps'].pop('computer_use')  # a copy from an older helper is measured again at once
        sb._jput(sb.paths()['state'] / 'caps.json', old)
        sb.machine_caps(1000.0 + 7 * 3600)
        self.assertEqual(len(calls), 4)

    def test_adb_devices_are_read_from_its_socket(self):
        srv = socket.socket()
        srv.bind(('127.0.0.1', 0))
        srv.listen(1)
        self.sb.ADB_ADDR = srv.getsockname()
        got = []

        def serve():
            c, _ = srv.accept()
            got.append(c.recv(64))
            body = b'R5CT1234\tdevice\nemulator-5554\toffline\n'
            c.sendall(b'OKAY' + b'%04x' % len(body) + body)
            c.close()

        threading.Thread(target=serve, daemon=True).start()
        self.assertEqual(self.sb._adb_devices(), 1)
        self.assertEqual(got, [b'000chost:devices'])
        srv.close()
        self.sb.ADB_ADDR = ('127.0.0.1', 1)  # nothing there: no server means no devices, and adb is never started
        self.assertEqual(self.sb._adb_devices(), 0)

    def test_caps_verb(self):
        self.sb.machine_caps = lambda now, force=False: {'os': 'linux', 'forced': force}
        r = self.sb.rpc_feat('caps', {'refresh': True}, 1.0, lambda: [])
        self.assertEqual(r, {'ok': True, 'caps': {'os': 'linux', 'forced': True}})


class Ask(unittest.TestCase):
    def setUp(self):
        self.sb = fresh_sb(tempfile.mkdtemp())

    def test_voice_lookup_only_uses_a_confirmed_plan(self):
        sb = self.sb
        tag = 'a' * 32
        with mock.patch.object(sb, 'account_status_ask') as status, \
                mock.patch.object(sb, 'run_claude_opus', return_value='answer') as run, \
                mock.patch.object(sb, 'claude_env', return_value={}) as env, sb.as_account(sb.ACCOUNT_DEFAULT):
            for unavailable in (None, dict(signed_in=False), dict(signed_in=True, method='api_key')):
                status.return_value = unavailable
                with self.assertRaises(sb.RpcError):
                    sb.ask_board('question', 'system', tag)
            status.return_value = dict(signed_in=True, method='claude.ai')
            env.return_value = {'ANTHROPIC_BASE_URL': 'custom'}
            with self.assertRaises(sb.RpcError):
                sb.ask_board('question', 'system', tag)
            env.return_value = {}
            sb.voice_lookup(dict(id=tag, cancel=True), 1)
            with self.assertRaises(sb.RpcError):
                sb.ask_board('question', 'system', tag)
            run.assert_not_called()
            self.assertEqual(sb.ask_board('question', 'system', tag), 'answer')
            self.assertEqual(run.call_args.kwargs['model'], 'haiku')
            self.assertTrue(callable(run.call_args.kwargs['cancelled']))

    def test_voice_lookup_uses_a_distinct_launcher_queue(self):
        sb = self.sb
        sb.launcher_status = lambda now: {'alive': True}
        marker = 'b' * 32
        def respond(_):
            question, = sb._asks_dir().glob('*.voice')
            self.assertEqual(sb._jget(question)['lookup'], marker)
            sb._jput(question.with_suffix('.result.json'), dict(ok=True, text='answer'))
        result = sb.rpc_ask(dict(prompt='question', system='guide'), time.time(), sleep=respond,
                            mac=True, lookup=marker)
        self.assertEqual(result['text'], 'answer')
        self.assertFalse(list(sb._asks_dir().glob('*.voice')))

    def test_voice_launcher_errors_do_not_echo_the_question(self):
        sb = self.sb
        sb.launcher_status = lambda now: {'alive': True}
        stop = threading.Event()
        with mock.patch.object(sb, 'ask_board', side_effect=RuntimeError('private question')):
            worker = threading.Thread(target=sb.ask_worker, args=(stop,), daemon=True)
            worker.start()
            try:
                with self.assertRaisesRegex(sb.RpcError, '^The board helper could not answer[.]$'):
                    sb.rpc_ask({'prompt': 'private question', 'system': 's'}, time.time(), mac=True, lookup='c'*32)
            finally:
                stop.set()
                worker.join(2)

    def test_pc_answers_inline(self):
        r = self.sb.rpc_ask({'prompt': 'p', 'system': 's'}, 1.0, ask=lambda p, s: f'{p}|{s}', mac=False)
        self.assertEqual(r['text'], 'p|s')
        with self.assertRaises(self.sb.RpcError):
            self.sb.rpc_ask({'prompt': 'p', 'system': 's'}, 1.0, ask=lambda p, s: 1 / 0, mac=False)
        with self.assertRaises(ValueError):
            self.sb.rpc_ask({'prompt': '', 'system': 's'}, 1.0, mac=False)

    def test_mac_needs_the_launcher(self):
        self.sb.launcher_status = lambda now: {'alive': False}
        with self.assertRaises(self.sb.RpcError) as e:
            self.sb.rpc_ask({'prompt': 'p', 'system': 's'}, time.time(), mac=True)
        self.assertIn('launcher', str(e.exception))

    def test_mac_asks_through_the_launcher(self):
        sb = self.sb
        sb.launcher_status = lambda now: {'alive': True}
        stop = threading.Event()
        threading.Thread(target=sb.ask_worker, args=(stop,), kwargs={'ask': lambda p, s: '{"machine": "desk"}'}, daemon=True).start()
        try:
            r = sb.rpc_ask({'prompt': 'p', 'system': 's'}, time.time(), mac=True)
            self.assertEqual(r['text'], '{"machine": "desk"}')
            self.assertEqual(list(sb._asks_dir().iterdir()), [])  # the asker cleans up after itself
        finally:
            stop.set()

    def test_mac_ask_errors_and_timeouts(self):
        sb = self.sb
        sb.launcher_status = lambda now: {'alive': True}
        stop = threading.Event()
        threading.Thread(target=sb.ask_worker, args=(stop,), kwargs={'ask': lambda p, s: 1 / 0}, daemon=True).start()
        try:
            with self.assertRaises(sb.RpcError) as e:
                sb.rpc_ask({'prompt': 'p', 'system': 's'}, time.time(), mac=True)
            self.assertIn("Claude didn't answer", str(e.exception))
        finally:
            stop.set()
        sb.ASK_WAIT = 0.3  # nobody answering
        with self.assertRaises(sb.RpcError) as e:
            sb.rpc_ask({'prompt': 'p', 'system': 's'}, time.time(), mac=True)
        self.assertIn('too long', str(e.exception))



class TwoChangesAtOnce(unittest.TestCase):
    """caps.json is read, changed and saved in one step (#313)."""
    make = AutoServer.make

    def test_two_computers_switched_off_at_the_same_moment_are_both_off(self):
        app = self.make()
        # Hold the first read until the second writer reaches the lock.
        lock = app.feat.auto.cfg_lock
        attempted = threading.Event()
        first_read = threading.Event()
        real = features.jload

        class Observed:
            def __enter__(self):
                if first_read.is_set():
                    attempted.set()
                lock.acquire()

            def __exit__(self, *args):
                lock.release()

        def slow(p, *a, **kw):
            d = real(p, *a, **kw)
            if Path(p) == app.feat.auto.cfg_file and not first_read.is_set():
                first_read.set()
                attempted.wait(10)
            return d

        with mock.patch.object(features, 'jload', slow), mock.patch.object(app.feat.auto, 'cfg_lock', Observed()):
            ts = [threading.Thread(target=app.feat.auto.set_setting, args=(n, {'on': False})) for n in ('desk', 'tower')]
            ts[0].start()
            self.assertTrue(first_read.wait(10))
            ts[1].start()
            for t in ts:
                t.join(15)
                self.assertFalse(t.is_alive())
            self.assertTrue(attempted.is_set())
        self.assertEqual({n: v['on'] for n, v in app.feat.auto.settings().items()}, {'desk': False, 'tower': False})


class AutoAllAgents(unittest.TestCase):
    """#221: Auto works for every agent (installed, signed in, folder, most room), /api/new and start_chat."""
    make = AutoServer.make

    def _ready_fleet(self):
        app = self.make()
        app.post('/api/prefs', {'ai_auto_machine': False, 'antigravity': True, 'opencode': True, 'copilot': True})
        app.fleet.state['desk'].update(
            os='mac',
            features=['flags', 'places', 'codex', 'antigravity', 'opencode', 'copilot', 'acp_report', 'sub_free'],
            accounts=[
                {'id': 'default', 'name': 'Default', 'agent': 'claude', 'installed': True, 'signed_in': True},
                {'id': 'codex-default', 'name': 'Default', 'agent': 'codex', 'installed': True, 'signed_in': True},
            ],
            antigravity={'state': 'ok', 'signed_in': True, 'version': '1.2.0'},
            opencode={'state': 'ok', 'signed_in': True, 'version': '0.9.0'},
            copilot={'state': 'ok', 'signed_in': True, 'version': '0.5.0'},
            sessions=[],
        )
        app.fleet.state['tower'].update(
            os='linux',
            features=['flags', 'places', 'codex', 'antigravity', 'opencode', 'copilot', 'acp_report', 'sub_free'],
            accounts=[
                {'id': 'default', 'name': 'Default', 'agent': 'claude', 'installed': True, 'signed_in': True},
                {'id': 'codex-default', 'name': 'Default', 'agent': 'codex', 'installed': True, 'signed_in': True},
            ],
            antigravity={'state': 'signed_out', 'signed_in': False, 'version': '1.2.0'},
            opencode={'state': 'missing', 'signed_in': None},
            copilot={'state': 'ok', 'signed_in': True, 'version': '0.5.0'},
            sessions=[],
        )
        return app

    def test_auto_start_without_optional_fields_before_and_after_disconnect(self):
        app = self._ready_fleet()
        app.fleet.state['tower']['online'] = False
        for agent in ('claude', 'codex', 'antigravity', 'opencode', 'copilot'):
            with self.subTest(agent=agent):
                body = {'machine': 'auto'}
                if agent != 'claude':
                    body['agent'] = agent
                app.fleet.state['desk']['online'] = True
                machine, plan = app.build_new_plan(body.copy())
                self.assertEqual(machine, 'auto')
                self.assertEqual(plan['req'].get('agent', 'claude'), agent)
                self.assertEqual((plan['req']['folder'], plan['req']['prompt']), ('', ''))
                app.fleet.state['desk']['online'] = False
                with self.assertRaises(server.HttpError) as caught:
                    app.post('/api/new', body)
                error = caught.exception
                self.assertEqual(error.code, 400)
                self.assertTrue(str(error))
                self.assertFalse(error.maybe_delivered)
                expected = {'desk'} if agent in ('antigravity', 'opencode') else {'desk', 'tower'}
                self.assertCountEqual(error.extra['offline'], expected)
        self.assertFalse(self.f.verbs('start'))

    def test_route_for_every_agent_checks_installed_and_signed_in(self):
        app = self._ready_fleet()
        # Antigravity: only Desk is signed in (Tower is signed_out)
        r = app.post('/api/route', {'prompt': 'Refactor the parser', 'agent': 'antigravity', 'rules': True})
        self.assertEqual(r['machine'], 'desk')
        # OpenCode: only Desk is installed (Tower is missing)
        r = app.post('/api/route', {'prompt': 'Refactor the parser', 'agent': 'opencode', 'rules': True})
        self.assertEqual(r['machine'], 'desk')
        # Copilot: both ready, Tower has more free RAM (44 vs 12.5)
        r = app.post('/api/route', {'prompt': 'Refactor the parser', 'agent': 'copilot', 'rules': True})
        self.assertEqual(r['machine'], 'tower')
        # Codex: both ready, Tower has garden-app checked out
        r = app.post('/api/route', {'prompt': 'Check tests', 'folder': 'garden-app', 'agent': 'codex', 'rules': True})
        self.assertEqual((r['machine'], r['folder']), ('tower', 'garden-app'))
        # Codex: Tower signed out -> picks Desk even for garden-app
        app.fleet.state['tower']['accounts'][1]['signed_in'] = False
        r = app.post('/api/route', {'prompt': 'Check tests', 'folder': 'garden-app', 'agent': 'codex', 'rules': True})
        self.assertEqual(r['machine'], 'desk')

    def test_most_room_prefers_fewer_busy_chats_before_free_memory(self):
        app = self._ready_fleet()
        # Tower has 44 GB free vs Desk 12.5 GB, but Tower has 3 busy chats while Desk has 0
        app.fleet.state['tower']['sessions'] = [
            {'sid': f's{i}', 'status': 'busy', 'stalled': False} for i in range(3)
        ]
        r = app.post('/api/route', {'prompt': 'Summarize notes', 'agent': 'claude', 'rules': True})
        self.assertEqual(r['machine'], 'desk')
        self.assertIn('Most room right now', r['why'])

    def test_auto_account_id_shared_across_agents_keeps_the_requested_agent(self):
        app = self._ready_fleet()
        app.fleet.state['desk']['accounts'].append(dict(id='work', name='Work', agent='claude', signed_in=True))
        app.fleet.state['tower']['accounts'].append(dict(id='work', name='Work', agent='codex', signed_in=True))
        body = dict(machine='auto', account='work', prompt='Check the tests')
        for fields, agent, computer in (({}, 'claude', 'desk'), ({'agent': 'claude'}, 'claude', 'desk'),
                                        ({'agent': 'codex'}, 'codex', 'tower')):
            with self.subTest(fields=fields):
                _, plan = app.build_new_plan(dict(body, **fields))
                self.assertEqual(plan['req'].get('agent', 'claude'), agent)
                self.assertEqual(plan['req']['account'], 'work')
                result = app.post('/api/new', dict(body, **fields))
                job = AutoServer.wait(self, result['job'])
                self.assertEqual((job['state'], job['machine']), ('done', computer))
        # Older clients could identify Codex by its account alone.
        _, plan = app.build_new_plan(dict(body, account='codex-default'))
        self.assertEqual(plan['req']['agent'], 'codex')

    def test_an_explicit_claude_start_never_switches_to_codex(self):
        app = self._ready_fleet()
        for machine in ('desk', 'auto'):
            body = dict(machine=machine, account='codex-default', prompt='Check the tests')
            with self.subTest(machine=machine):
                with self.assertRaisesRegex(server.HttpError, 'Choose a Claude account'):
                    app.build_new_plan(dict(body, agent='claude'))
                _, plan = app.build_new_plan(body)
                self.assertEqual(plan['req']['agent'], 'codex')

    def test_new_session_on_auto_for_codex_and_acp(self):
        app = self._ready_fleet()
        r = app.post('/api/new', {'machine': 'auto', 'agent': 'codex', 'prompt': 'Check garden-app', 'folder': 'garden-app'})
        j = AutoServer.wait(self, r['job'])
        self.assertEqual((j['state'], j['machine']), ('done', 'tower'))
        self.assertIn('Auto picked Tower.', j['picked'])

        r2 = app.post('/api/new', {'machine': 'auto', 'agent': 'antigravity', 'prompt': 'Review PR', 'folder': 'switchboard'})
        j2 = AutoServer.wait(self, r2['job'])
        self.assertEqual((j2['state'], j2['machine']), ('done', 'desk'))
        self.assertIn('Auto picked Desk.', j2['picked'])

        r3 = app.post('/api/new', {'machine': 'auto', 'agent': 'copilot', 'prompt': 'Summarize notes', 'folder': ''})
        j3 = AutoServer.wait(self, r3['job'])
        self.assertEqual((j3['state'], j3['machine']), ('done', 'tower'))

    def test_start_chat_without_machine_uses_auto(self):
        parent_sid = 'aa' * 4 + '-1111-2222-3333-444444444444'
        parent_row = {
            'sid': parent_sid, 'agent': 'claude', 'status': 'busy', 'state': 'busy', 'alive': True,
            'folder': 'garden-app', 'account': 'default', 'name': 'Main', 'mtime': time.time(),
        }

        class ReadyFake(Fake):
            def __call__(self, target, req, timeout):
                r = super().__call__(target, req, timeout)
                if req['verb'] == 'list':
                    if target != 'me@x':
                        r = dict(r, sessions=[parent_row])
                    r = dict(r, features=['flags', 'places', 'codex', 'antigravity', 'opencode', 'copilot', 'acp_report', 'sub_free'],
                             os='mac' if target == 'me@x' else 'linux',
                             accounts=[
                                 {'id': 'default', 'name': 'Default', 'agent': 'claude', 'installed': True, 'signed_in': True},
                                 {'id': 'codex-default', 'name': 'Default', 'agent': 'codex', 'installed': True, 'signed_in': True},
                             ],
                             antigravity={'state': 'ok', 'signed_in': True, 'version': '1.2.0'} if target == 'me@x' else {'state': 'signed_out', 'signed_in': False},
                             opencode={'state': 'ok', 'signed_in': True, 'version': '0.9.0'} if target == 'me@x' else {'state': 'missing'},
                             copilot={'state': 'ok', 'signed_in': True, 'version': '0.5.0'})
                return r

        app = self.make(fake=ReadyFake())
        app.post('/api/prefs', {'ai_auto_machine': False, 'chat_starts': True, 'antigravity': True, 'opencode': True, 'copilot': True})
        app.fleet.poll()
        # Tower is parent, but Antigravity is only signed in on Desk -> start_chat without machine picks Desk
        res = app.post('/api/subchats', {
            'from': {'machine': 'tower', 'sid': parent_sid},
            'agent': 'antigravity',
            'task': 'Check switchboard logs',
        })
        self.assertEqual(res['machine'], 'desk')
        self.assertIn('Auto picked Desk.', res.get('note', ''))
        # Explicit machine='auto' with Codex and folder garden-app picks Tower (has garden-app)
        res2 = app.post('/api/subchats', {
            'from': {'machine': 'tower', 'sid': parent_sid},
            'machine': 'auto',
            'agent': 'codex',
            'folder': 'garden-app',
            'task': 'Run tests',
        })
        self.assertEqual(res2['machine'], 'tower')

    def test_fifty_deterministic_routing_cases(self):
        """Exercise 50+ combinations of agent, online/offline, signed-in/out, repos, busy load, and free RAM."""
        cases = []
        agents = ['claude', 'codex', 'antigravity', 'opencode', 'copilot']
        for ag in agents:
            for d_on, t_on in [(True, True), (True, False), (False, True)]:
                for d_busy, t_busy in [(0, 0), (0, 2), (2, 0)]:
                    for folder in ('', 'switchboard', 'garden-app'):
                        cases.append((ag, d_on, t_on, d_busy, t_busy, folder))
        self.assertGreaterEqual(len(cases), 50)
        app = self._ready_fleet()
        # Make both machines ready for all 5 agents in the matrix
        app.fleet.state['tower']['antigravity'] = {'state': 'ok', 'signed_in': True, 'version': '1.2.0'}
        app.fleet.state['tower']['opencode'] = {'state': 'ok', 'signed_in': True, 'version': '0.9.0'}
        for ag, d_on, t_on, d_busy, t_busy, folder in cases:
            app.fleet.state['desk']['online'] = d_on
            app.fleet.state['tower']['online'] = t_on
            app.fleet.state['desk']['sessions'] = [{'sid': f'd{i}', 'status': 'busy', 'stalled': False} for i in range(d_busy)]
            app.fleet.state['tower']['sessions'] = [{'sid': f't{i}', 'status': 'busy', 'stalled': False} for i in range(t_busy)]
            r = app.post('/api/route', {'prompt': 'Do the work', 'folder': folder, 'agent': ag, 'rules': True})
            picked = r['machine']
            # Never picks an offline computer
            self.assertTrue(app.fleet.state[picked]['online'], f'picked offline in {(ag, d_on, t_on, d_busy, t_busy, folder)}')
            if d_on and t_on:
                if folder == 'switchboard':
                    self.assertEqual(picked, 'desk')
                elif folder == 'garden-app':
                    self.assertEqual(picked, 'tower')
                elif d_busy != t_busy:
                    self.assertEqual(picked, 'desk' if d_busy < t_busy else 'tower')
                else:
                    self.assertEqual(picked, 'tower')  # Tower has 44 GB free vs Desk 12.5 GB


if __name__ == '__main__':
    unittest.main()
