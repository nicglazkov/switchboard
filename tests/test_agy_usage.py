"""Antigravity usage reading (agent/sb.py) and server pass-through (server/fleet.py, #959)."""
import json
import os
import stat
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'agent'))
sys.path.insert(0, str(ROOT / 'server'))

import fleet  # noqa: E402
import sb  # noqa: E402
import server  # noqa: E402

T0 = 1_800_000_000.0


def _sample_agy_json(gemini_week=0.90, gemini_5h=0.61, tp_week=1.0, tp_5h=0.75,
                     gemini_reset='2027-01-01T20:03:40Z', five_reset='2026-12-27T09:49:40Z',
                     extra_groups=None, extra_top=None):
    groups = [
        {
            'name': 'Gemini Models',
            'buckets': [
                {'id': 'gemini-weekly', 'name': 'Weekly Limit Remaining', 'window': 'weekly',
                 'remaining_fraction': gemini_week, **({'reset_time': gemini_reset} if gemini_reset else {})},
                {'id': 'gemini-5h', 'name': 'Five Hour Limit Remaining', 'window': '5h',
                 'remaining_fraction': gemini_5h, **({'reset_time': five_reset} if five_reset else {})},
            ],
        },
        {
            'name': 'Claude and GPT models',
            'buckets': [
                {'id': '3p-weekly', 'name': 'Weekly Limit Remaining', 'window': 'weekly',
                 'remaining_fraction': tp_week},
                {'id': '3p-5h', 'name': 'Five Hour Limit Remaining', 'window': '5h',
                 'remaining_fraction': tp_5h, **({'reset_time': five_reset} if five_reset else {})},
            ],
        },
    ]
    if extra_groups:
        groups.extend(extra_groups)
    out = {'status': 'SUCCESS', 'command': {'name': 'usage', 'data': {'groups': groups}}}
    if extra_top:
        out.update(extra_top)
    return out


class AgyUsageParserTests(unittest.TestCase):
    def test_usage_identity_is_stable_and_only_the_digest_travels(self):
        raw = _sample_agy_json(extra_top={'user_email': 'Test@example.org'})
        agy = sb.agy_usage_report(raw, T0)
        codex = sb.codex_report({'account': {'account': {'type': 'chatgpt', 'email': ' test@example.org ', 'planType': 'plus'}}}, T0)
        for report in (agy, codex):
            wire = fleet.clean_account(report)
            self.assertEqual(wire['usage_id'], agy['usage_id'])
            self.assertRegex(wire['usage_id'], r'^[a-f0-9]{32}$')
            self.assertNotIn('@', json.dumps([report, wire]))
            self.assertNotIn('usage_id', fleet.clean_account(dict(report, usage_id='test@example.org')))
        def of(**kw):
            return sb.codex_report({'account': {'account': {'type': 'chatgpt', 'email': 'test@example.org', **kw}}}, T0).get('usage_id')
        self.assertIsNone(of(planType='team'), 'a work plan that names no workspace could be any of them')
        self.assertIsNone(of(), 'nor one that names no plan')
        self.assertNotEqual(of(planType='team', workspaceName='Example team'), agy['usage_id'])
        work = sb.usage_identity('test@example.org', workspace='Example team')
        self.assertNotEqual(work['usage_id'], agy['usage_id'])
        self.assertNotIn('Example team', json.dumps(work))
        self.assertNotEqual(sb.usage_identity('other@example.org')['usage_id'], agy['usage_id'])
        self.assertNotIn('usage_id', sb.agy_usage_report(_sample_agy_json(), T0))
        raw['command']['data']['email'] = 'other@example.org'
        self.assertNotIn('usage_id', sb.agy_usage_report(raw, T0))

    def test_used_and_left_converted_once_and_groups_kept_apart(self):
        raw = _sample_agy_json(gemini_week=0.90, gemini_5h=0.61, tp_week=1.0, tp_5h=0.0)
        rep = sb.agy_usage_report(raw, T0)
        self.assertIsNotNone(rep)
        self.assertEqual(rep['agent'], 'antigravity')
        self.assertEqual(rep['at'], T0)
        by_key = {(r['label'], r['kind']): r for r in rep['limits']}
        self.assertEqual(set(by_key.keys()), {
            ('Gemini Models', 'weekly_scoped'),
            ('Gemini Models', 'session_scoped'),
            ('Claude and GPT models', 'weekly_scoped'),
            ('Claude and GPT models', 'session_scoped'),
        })
        self.assertEqual(by_key[('Gemini Models', 'weekly_scoped')]['pct'], 10.0)
        self.assertEqual(by_key[('Gemini Models', 'session_scoped')]['pct'], 39.0)
        self.assertEqual(by_key[('Claude and GPT models', 'weekly_scoped')]['pct'], 0.0)
        self.assertEqual(by_key[('Claude and GPT models', 'session_scoped')]['pct'], 100.0)
        self.assertEqual(by_key[('Claude and GPT models', 'session_scoped')]['severity'], 'reached')
        # Missing reset_time (normal when 0% used) is kept with reset=None
        self.assertIsNone(by_key[('Claude and GPT models', 'weekly_scoped')]['reset'])
        self.assertIsNotNone(by_key[('Gemini Models', 'weekly_scoped')]['reset'])

    def test_only_zero_remaining_means_reached(self):
        for left in (0.004, 0.0004, 1e-20, 0.0):
            with self.subTest(left=left):
                row = sb.agy_usage_report(_sample_agy_json(gemini_week=left), T0)['limits'][0]
                self.assertAlmostEqual(row['pct'], (1 - left) * 100)
                self.assertEqual(row['pct'] == 100, left == 0)
                self.assertEqual(row['severity'], 'reached' if left == 0 else None)

    def test_missing_null_or_odd_remaining_fraction_skipped(self):
        raw = {
            'command': {
                'data': {
                    'groups': [
                        {
                            'name': 'Gemini Models',
                            'buckets': [
                                {'id': 'gemini-weekly', 'window': 'weekly', 'remaining_fraction': None},
                                {'id': 'gemini-5h', 'window': '5h'},  # missing
                            ],
                        },
                        {
                            'name': 'Claude and GPT models',
                            'buckets': [
                                {'id': '3p-weekly', 'window': 'weekly', 'remaining_fraction': -0.2},
                                {'id': '3p-5h', 'window': '5h', 'remaining_fraction': 1.5},
                            ],
                        },
                    ]
                }
            }
        }
        self.assertIsNone(sb.agy_usage_report(raw, T0))
        # Bool, string, NaN, inf also rejected individually
        for bad in (True, False, '0.5', float('nan'), float('inf'), -float('inf')):
            self.assertIsNone(sb._agy_used_pct(bad))

    def test_unknown_bucket_or_group_skipped_while_rest_kept(self):
        raw = _sample_agy_json(
            gemini_week=0.80,
            gemini_5h=0.50,
            extra_groups=[
                {
                    'name': 'Unknown Future Group',
                    'buckets': [{'id': 'future-weekly', 'window': 'weekly', 'remaining_fraction': 0.1}],
                }
            ],
        )
        raw['command']['data']['groups'][0]['buckets'].append(
            {'id': 'gemini-daily', 'window': 'daily', 'remaining_fraction': 0.2}
        )
        raw['command']['data']['groups'][0]['buckets'].append(
            {'id': '3p-5h', 'window': '5h', 'remaining_fraction': 0.2}  # wrong group
        )
        rep = sb.agy_usage_report(raw, T0)
        self.assertIsNotNone(rep)
        self.assertEqual(len(rep['limits']), 4)
        labels = {r['label'] for r in rep['limits']}
        self.assertEqual(labels, {'Gemini Models', 'Claude and GPT models'})


class AgyUsageStandInTests(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix='sb-agy-usage-'))
        self.home = self.tmp / 'home'
        self.home.mkdir()
        self.state = self.tmp / 'state'
        self.state.mkdir()
        self.calls_log = self.tmp / 'calls.log'
        self.fake_agy = self.tmp / 'agy'
        self.env_patch = mock.patch.dict(os.environ, {
            'HOME': str(self.home),
            'SWITCHBOARD_HUB_URL': 'http://127.0.0.1:1',
            'SWITCHBOARD_NODE_CONTROL': '127.0.0.1:1',
            'SWITCHBOARD_AGY': str(self.fake_agy),
        })
        self.env_patch.start()
        self.paths_patch = mock.patch.object(sb, 'paths', return_value={
            'state': self.state, 'cfg': self.state, 'log': self.state / 'sb.log', 'home': self.home,
        })
        self.paths_patch.start()
        self.opt_on = True
        self.opt_patch = mock.patch.object(sb, 'option', side_effect=lambda k: self.opt_on if k == sb.ACP_KEY else False)
        self.opt_patch.start()
        self.nowin_patch = mock.patch.object(sb, '_agy_no_window', return_value=True)
        self.nowin_patch.start()
        # Run the same Python fixture where CreateProcess does not interpret a shebang.
        if os.name == 'nt':
            ask = sb.agy_usage_ask

            def launch(argv, **kwargs):
                return sb.subprocess.run([sys.executable, *argv], **kwargs)

            def fixture(exe, run=None, env=None):
                if exe == str(self.fake_agy) and run is None:
                    run = launch
                return ask(exe, run=run, env=env)

            patch = mock.patch.object(sb, 'agy_usage_ask', fixture)
            patch.start()
            self.addCleanup(patch.stop)
        sb.agy_signed_put(True, now=T0)

    def tearDown(self):
        self.nowin_patch.stop()
        self.opt_patch.stop()
        self.paths_patch.stop()
        self.env_patch.stop()

    def _write_agy(self, body_py):
        script = f'#!{sys.executable}\nimport os, sys, json, time\nwith open({str(self.calls_log)!r}, "a") as f: f.write(" ".join(sys.argv[1:]) + "\\n")\n{body_py}\n'
        self.fake_agy.write_text(script, encoding='utf-8')
        self.fake_agy.chmod(self.fake_agy.stat().st_mode | stat.S_IXUSR)

    def _calls(self):
        return self.calls_log.read_text(encoding='utf-8').splitlines() if self.calls_log.exists() else []

    def test_standin_success_strips_email_and_token(self):
        payload = _sample_agy_json(
            gemini_week=0.85, gemini_5h=0.40,
            extra_top={'user_email': 'secret@example.com', 'access_token': 'tok-never-keep-999'},
        )
        self._write_agy(f'print(json.dumps({payload!r}))')
        res = sb.agy_usage_refresh(now=T0, exe=str(self.fake_agy), ver='1.6.4')
        self.assertIsNone(res['error'])
        self.assertEqual(res['report']['at'], T0)
        saved_text = (self.state / 'agy_usage.json').read_text(encoding='utf-8')
        self.assertNotIn('secret@example.com', saved_text)
        self.assertNotIn('tok-never-keep-999', saved_text)
        # Wire includes usage when signed in and >= 1.5.28
        with mock.patch.object(sb, 'agy_find', return_value=(str(self.fake_agy), '1.6.4')):
            wire = sb.agy_wire(T0, wait=False)
        self.assertEqual(wire['state'], 'ok')
        self.assertIn('usage', wire)
        self.assertEqual(len(wire['usage']['limits']), 4)

    def test_login_change_discards_cache_and_late_results(self):
        def refresh():
            return sb.agy_usage_refresh(now=T0, exe='agy', ver='1.5.28', env={'HOME': str(self.home)})

        for outcome in (_sample_agy_json(), OSError('late failure'), sb._AgySignedOut()):
            with mock.patch.object(sb, 'agy_usage_ask', return_value=_sample_agy_json()):
                refresh()
            sb.agy_signed_put(True, now=T0)
            sb.agy_usage_soon()
            self.assertEqual(sb.agy_usage_view()['at'], T0)

            def switch(*args, **kwargs):
                sb.agy_signed_put(False, now=T0)
                sb.agy_signed_put(True, now=T0)
                self.assertIsNone(sb.agy_usage_view())
                if isinstance(outcome, Exception):
                    raise outcome
                return outcome

            with mock.patch.object(sb, 'agy_usage_ask', side_effect=switch):
                self.assertIsNone(refresh())
            self.assertTrue(sb.agy_signed()[0])
            self.assertIsNone(sb.agy_usage_view())
            self.assertTrue(sb.agy_usage_due(T0, 900))

    def test_replacing_a_signed_in_account_clears_usage(self):
        self._write_agy(f'print(json.dumps({_sample_agy_json()!r}))')
        sb.agy_usage_refresh(now=T0, exe=str(self.fake_agy), ver='1.5.28')
        self.assertIsNotNone(sb.agy_usage_view())
        sb.agy_usage_soon(changed=True)
        self.assertIsNone(sb.agy_usage_view())
        sb.agy_usage_refresh(now=T0, exe=str(self.fake_agy), ver='1.5.28')
        self.assertIsNotNone(sb.agy_usage_view())
        sb.agy_signed_put(True, now=T0, in_file=True)
        self.assertIsNone(sb.agy_usage_view())

    def test_unexpected_error_is_private_even_without_a_report(self):
        private = '/private/example-folder/agy'
        with mock.patch.object(sb, 'agy_usage_ask', side_effect=OSError(private)), mock.patch.object(sb, 'log') as log:
            result = sb.agy_usage_refresh(now=T0, exe='agy', ver='1.5.28', env={'HOME': str(self.home)})
        self.assertEqual(result['error'], 'Antigravity usage could not be read')
        self.assertNotIn(private, str(log.call_args_list))
        self.assertNotIn(private, sb._agy_usage_file().read_text())
        self.assertNotIn(private, str(sb.agy_usage_view()))
        # Older helpers could send arbitrary errors, including without an agent field.
        wire = {'state': 'ok', 'signed_in': True, 'usage': {'error': private}}
        self.assertEqual(fleet.clean_acp(wire, 'antigravity')['usage']['error'], result['error'])

    def test_non_json_output_keeps_last_good_numbers_and_sets_error(self):
        payload = _sample_agy_json(gemini_week=0.70, gemini_5h=0.55)
        self._write_agy(f'print(json.dumps({payload!r}))')
        sb.agy_usage_refresh(now=T0, exe=str(self.fake_agy), ver='1.6.4')

        self._write_agy('print("not json at all: secret@example.com")')
        res = sb.agy_usage_refresh(now=T0 + 600, exe=str(self.fake_agy), ver='1.6.4')
        self.assertIsNotNone(res['error'])
        self.assertIsNotNone(res['report'])
        self.assertEqual(res['report']['at'], T0)  # original age kept
        by_key = {(r['label'], r['kind']): r['pct'] for r in res['report']['limits']}
        self.assertEqual(by_key[('Gemini Models', 'weekly_scoped')], 30.0)  # never became 0%
        log_file = self.state / 'sb.log'
        if log_file.exists():
            self.assertNotIn('secret@example.com', log_file.read_text(encoding='utf-8'))

    def test_hanging_run_times_out_and_keeps_last_numbers(self):
        payload = _sample_agy_json(gemini_week=0.60, gemini_5h=0.25)
        self._write_agy(f'print(json.dumps({payload!r}))')
        sb.agy_usage_refresh(now=T0, exe=str(self.fake_agy), ver='1.6.4')

        self._write_agy('time.sleep(5)')
        with mock.patch.object(sb, 'AGY_USAGE_TIMEOUT', 0.15):
            res = sb.agy_usage_refresh(now=T0 + 600, exe=str(self.fake_agy), ver='1.6.4')
        self.assertIn('too long', res['error'])
        self.assertEqual(res['report']['at'], T0)
        by_key = {(r['label'], r['kind']): r['pct'] for r in res['report']['limits']}
        self.assertEqual(by_key[('Gemini Models', 'session_scoped')], 75.0)

    def test_signed_out_between_two_reads_updates_state_and_stops_asking(self):
        payload = _sample_agy_json(gemini_week=0.50)
        self._write_agy(f'print(json.dumps({payload!r}))')
        sb.agy_usage_refresh(now=T0, exe=str(self.fake_agy), ver='1.6.4')
        self.assertEqual(len(self._calls()), 1)

        # Exit code 1 means signed out
        self._write_agy('sys.exit(1)')
        sb.agy_usage_refresh(now=T0 + 600, exe=str(self.fake_agy), ver='1.6.4')
        self.assertEqual(sb.agy_signed()[0], False)
        self.assertEqual(len(self._calls()), 2)

        with mock.patch.object(sb, 'agy_find', return_value=(str(self.fake_agy), '1.6.4')):
            wire = sb.agy_wire(T0 + 600, wait=False)
        self.assertEqual(wire['state'], 'signed_out')
        self.assertNotIn('usage', wire)

        # Third call while signed out does NOT run agy at all
        self.assertIsNone(sb.agy_usage_refresh(now=T0 + 1200, exe=str(self.fake_agy), ver='1.6.4'))
        self.assertEqual(len(self._calls()), 2)

    def test_turned_off_or_old_version_never_runs_agy(self):
        payload = _sample_agy_json(gemini_week=0.50)
        self._write_agy(f'print(json.dumps({payload!r}))')
        sb.agy_usage_refresh(now=T0, exe=str(self.fake_agy), ver='1.6.4')
        self.assertEqual(len(self._calls()), 1)

        # Turning Antigravity off hides it and stops reads even though cached file exists
        self.opt_on = False
        self.assertIsNone(sb.agy_usage_refresh(now=T0 + 600, exe=str(self.fake_agy), ver='1.6.4'))
        self.assertEqual(sb.agy_or_nothing(T0 + 600), {})
        self.assertEqual(len(self._calls()), 1)

        # Turning back on with agy < 1.5.28 does not run agy usage
        self.opt_on = True
        self.assertIsNone(sb.agy_usage_refresh(now=T0 + 600, exe=str(self.fake_agy), ver='1.5.27'))
        self.assertEqual(len(self._calls()), 1)

        with mock.patch.object(sb, 'agy_find', return_value=(str(self.fake_agy), '1.5.27')):
            self.assertNotIn('usage', sb.agy_wire(T0))
        sb.agy_usage_refresh(now=T0 + 600, exe=str(self.fake_agy), ver='1.5.28')
        self.assertEqual(len(self._calls()), 2)
        with mock.patch.object(sb, 'agy_find', return_value=(str(self.fake_agy), '1.5.28')):
            self.assertIn('usage', sb.agy_wire(T0))


class ServerAgyUsageTests(unittest.TestCase):
    def _make_fleet(self):
        machines = [
            {'name': 'studio', 'label': 'Studio', 'target': 'stub:studio'},
            {'name': 'laptop', 'label': 'Laptop', 'target': 'stub:laptop'},
        ]
        clock = [T0]
        responses = {}

        def transport(target, req, timeout):
            name = target.split(':', 1)[1]
            r = responses[name]
            if isinstance(r, Exception):
                raise r
            return r

        fl = fleet.Fleet(machines, transport, clock=lambda: clock[0])
        return fl, responses, clock

    def test_offline_computer_keeps_old_numbers_with_age_not_zero(self):
        fl, responses, clock = self._make_fleet()
        rep = sb.agy_usage_report(_sample_agy_json(gemini_week=0.72, gemini_5h=0.40), T0)
        responses['studio'] = {
            'ok': True, 'sessions': [], 'features': ['accounts', 'antigravity'],
            'antigravity': {'state': 'ok', 'signed_in': True, 'version': '1.6.4', 'need': '1.5.28', 'usage': rep},
        }
        responses['laptop'] = {'ok': True, 'sessions': [], 'features': ['accounts']}
        fl.poll()
        snap1 = fl.snapshot()
        studio1 = next(m for m in snap1['machines'] if m['name'] == 'studio')
        self.assertEqual(studio1['antigravity']['usage']['at'], T0)
        self.assertEqual(len(studio1['antigravity']['usage']['limits']), 4)

        # Studio goes offline an hour later: old numbers stay with original `at`, NOT zero!
        clock[0] = T0 + 3600
        responses['studio'] = OSError('connection refused')
        fl.poll()
        snap2 = fl.snapshot()
        studio2 = next(m for m in snap2['machines'] if m['name'] == 'studio')
        self.assertFalse(studio2['online'])
        self.assertEqual(studio2['antigravity']['usage']['at'], T0)
        by_key = {(r['label'], r['kind']): r['pct'] for r in studio2['antigravity']['usage']['limits']}
        self.assertEqual(by_key[('Gemini Models', 'weekly_scoped')], 28.0)

    def test_server_hides_antigravity_usage_when_pref_off(self):
        fl, responses, clock = self._make_fleet()
        rep = sb.agy_usage_report(_sample_agy_json(gemini_week=0.72), T0)
        responses['studio'] = {
            'ok': True, 'sessions': [], 'features': ['accounts', 'antigravity'],
            'antigravity': {'state': 'ok', 'signed_in': True, 'version': '1.6.4', 'need': '1.5.28', 'usage': rep},
        }
        responses['laptop'] = {'ok': True, 'sessions': [], 'features': ['accounts']}
        state_dir, cfg_dir = Path(tempfile.mkdtemp()), Path(tempfile.mkdtemp())
        app = server.App(fl, state_dir=state_dir, web_dir=state_dir, cfg_dir=cfg_dir,
                         sleep=lambda s: None, poll_every=0, clock=lambda: clock[0])
        fl.poll()
        # Off by default -> antigravity and its usage are omitted from /api/sessions
        s_off = app.get('/api/sessions')
        studio_off = next(m for m in s_off['machines'] if m['name'] == 'studio')
        self.assertNotIn('antigravity', studio_off)
        # Turn antigravity on -> usage appears with its limits
        app.post('/api/prefs', {'antigravity': True})
        s_on = app.get('/api/sessions')
        studio_on = next(m for m in s_on['machines'] if m['name'] == 'studio')
        self.assertIn('antigravity', studio_on)
        self.assertEqual(studio_on['antigravity']['usage']['at'], T0)
        # Turn antigravity back off -> hidden again
        app.post('/api/prefs', {'antigravity': False})
        s_off2 = app.get('/api/sessions')
        studio_off2 = next(m for m in s_off2['machines'] if m['name'] == 'studio')
        self.assertNotIn('antigravity', studio_off2)

    def test_two_accounts_of_one_agent_never_swap_numbers_and_old_helper_still_works(self):
        fl, responses, _ = self._make_fleet()
        rep_studio = sb.agy_usage_report(_sample_agy_json(gemini_week=0.80, tp_week=0.60), T0)
        rep_laptop = sb.agy_usage_report(_sample_agy_json(gemini_week=0.25, tp_week=0.90), T0)
        responses['studio'] = {
            'ok': True, 'sessions': [], 'features': ['accounts', 'antigravity'],
            'accounts': [
                {'id': 'codex-a', 'name': 'Codex A', 'agent': 'codex', 'signed_in': True,
                 'usage': {'at': T0, 'limits': [{'kind': 'weekly_all', 'pct': 12.0}]}},
                {'id': 'codex-b', 'name': 'Codex B', 'agent': 'codex', 'signed_in': True,
                 'usage': {'at': T0, 'limits': [{'kind': 'weekly_all', 'pct': 88.0}]}},
            ],
            'antigravity': {'state': 'ok', 'signed_in': True, 'version': '1.6.4', 'need': '1.5.28', 'usage': rep_studio},
        }
        responses['laptop'] = {
            'ok': True, 'sessions': [], 'features': ['accounts', 'antigravity'],
            'antigravity': {'state': 'ok', 'signed_in': True, 'version': '1.6.4', 'need': '1.5.28', 'usage': rep_laptop},
        }
        fl.poll()
        snap = fl.snapshot()
        studio = next(m for m in snap['machines'] if m['name'] == 'studio')
        laptop = next(m for m in snap['machines'] if m['name'] == 'laptop')

        # Two Codex accounts on same machine keep distinct numbers
        accts = {a['id']: a['usage']['limits'][0]['pct'] for a in studio['accounts']}
        self.assertEqual(accts, {'codex-a': 12.0, 'codex-b': 88.0})

        # Two computers' Antigravity accounts keep distinct numbers
        studio_agy = {(r['label'], r['kind']): r['pct'] for r in studio['antigravity']['usage']['limits']}
        laptop_agy = {(r['label'], r['kind']): r['pct'] for r in laptop['antigravity']['usage']['limits']}
        self.assertEqual(studio_agy[('Gemini Models', 'weekly_scoped')], 20.0)
        self.assertEqual(laptop_agy[('Gemini Models', 'weekly_scoped')], 75.0)
        self.assertEqual(studio_agy[('Claude and GPT models', 'weekly_scoped')], 40.0)
        self.assertEqual(laptop_agy[('Claude and GPT models', 'weekly_scoped')], 10.0)

        # Old helper with no `usage` key in antigravity still cleans fine
        old_clean = fleet.clean_acp({'state': 'ok', 'signed_in': True, 'version': '1.5.28', 'need': '1.5.28'}, 'antigravity')
        self.assertEqual(old_clean['state'], 'ok')
        self.assertNotIn('usage', old_clean)


if __name__ == '__main__':
    unittest.main()
