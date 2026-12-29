"""Tests for per-agent helper adapters and per-agent feature capabilities (#173)."""
import sys
import unittest
from pathlib import Path
from unittest import mock


_PRIVATE = ('agent/sb.py', 'server/fleet.py')
if not all((Path(__file__).resolve().parents[1] / path).is_file() for path in _PRIVATE):
    raise unittest.SkipTest('Private files are missing from this export.')

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'agent'))
sys.path.insert(0, str(ROOT / 'server'))
import fleet as fleet_mod  # noqa: E402
import sb  # noqa: E402


class AgentAdapters173Tests(unittest.TestCase):
    def test_busy_acp_history_keeps_id_and_reads_the_next_chat(self):
        bad, locked, good = 'a' * 32, 'c' * 32, 'b' * 32
        files = [Path(k + '.json') for k in (bad, locked, good)]
        record = {'first': 'hello', 'created': 2}
        with mock.patch.object(sb, '_acp_all', return_value=files), \
                mock.patch.object(sb, 'agent_conf', return_value={}), \
                mock.patch.object(sb, '_acp_file', return_value=mock.Mock(stat=mock.Mock(side_effect=[PermissionError(), FileNotFoundError()]))), \
                mock.patch.object(sb, '_acp_read', side_effect=[PermissionError(), record, record]):
            rows, seen, partial = sb.acp_browse_rows(0, '', {})
        self.assertTrue(partial)
        self.assertEqual(set(seen), {bad, locked, good})
        self.assertEqual([row['sid'] for row in rows], [good])

    def test_provider_usage_uses_the_adapter_without_an_account_id(self):
        adapter = sb.agent_adapter('antigravity')
        req = {'verb': 'account_usage', 'provider': 'antigravity'}
        with mock.patch.object(adapter, 'account_usage', return_value={'ok': True}) as read:
            self.assertTrue(sb.rpc(req, 100)['ok'])
            read.assert_called_once_with(None, req, 100)

    def test_adapters_register_every_agent_behind_one_interface(self):
        for name in ('claude', 'codex', 'antigravity', 'opencode', 'copilot'):
            ad = sb.agent_adapter(name)
            self.assertIsNotNone(ad, f'missing adapter for {name}')
            self.assertIsInstance(ad, sb.AgentAdapter)
            self.assertEqual(ad.name, name)
            self.assertTrue(ad.features())

    @mock.patch.object(sb, 'AGENT_FEATURES', ('antigravity', 'opencode', 'copilot', 'agy_pick'))
    def test_agent_features_map_reflects_each_agents_controls(self):
        fmap = sb.agent_features_map()
        self.assertIn('fresh', fmap['claude'])
        self.assertIn('remote_link', fmap['claude'])
        self.assertIn('computer_use', fmap['claude'])

        self.assertIn('fresh', fmap['codex'])
        self.assertIn('handoff', fmap['codex'])
        self.assertIn('compact', fmap['codex'])
        self.assertIn('fork', fmap['codex'])
        self.assertIn('model_once', fmap['codex'])
        self.assertNotIn('remote_link', fmap['codex'])
        self.assertNotIn('computer_use', fmap['codex'])

        for acp in ('antigravity', 'opencode', 'copilot'):
            self.assertIn('model_once', fmap[acp])
            self.assertIn('continue', fmap[acp])
            self.assertIn('answer', fmap[acp])
            self.assertIn('browse', fmap[acp])
            self.assertNotIn('summary', fmap[acp])
            self.assertNotIn('terminal', fmap[acp])

    def test_machine_must_support_one_time_models_and_forks(self):
        raw = dict.fromkeys(('claude', 'codex'), ['start', 'fork', 'model_once'])
        self.assertEqual(fleet_mod.agent_controls(raw, set(), {}, 'linux'), {'claude': ['start'], 'codex': ['start']})

    def test_direct_requests_and_visible_controls_share_the_same_legacy_guards(self):
        raw = {'codex': ['start', 'answer', 'interrupt', 'fork', 'compact', 'fresh', 'handoff', 'model_once']}
        for features in ([], ['fork'], ['fork', 'codex_fork', 'codex_fresh', 'model_once']):
            machine = {'agent_features': raw, 'features': features}
            shown = fleet_mod.agent_controls(raw, features, {}, 'linux')['codex']
            for action in raw['codex'] + ['remote_link']:
                self.assertEqual(fleet_mod.allows_control(machine, 'codex', action), action in shown)

    def test_missing_agent_rows_keep_legacy_actions(self):
        for table in ({}, {'antigravity': []}):
            machine = {'agent_features': table, 'features': ['fork', 'codex_fork', 'codex_fresh']}
            for agent in ('claude', 'codex'):
                self.assertTrue(fleet_mod.allows_start(machine, agent))
                for action in ('resume', 'relaunch', 'model_once', 'fresh', 'handoff', 'fork', 'compact'):
                    self.assertTrue(fleet_mod.allows_control(machine, agent, action), (agent, action))
        self.assertFalse(fleet_mod.allows_start({'agent_features': {'claude': []}}, 'claude'))

    def test_server_only_forwards_real_controls(self):
        agents = set(fleet_mod.ACP)
        self.assertEqual(agents, set(sb.ACP_AGENTS))
        prefs = dict.fromkeys(agents, True)
        features = agents | {'agy_pick', 'model_once', 'fork', 'codex_fork', 'codex_fresh'}
        with mock.patch.object(sb, 'AGENT_FEATURES', features):
            raw = sb.agent_features_map()
        visible = features | {info['feature'] for info in fleet_mod.ACP.values()}
        self.assertEqual(fleet_mod.agent_controls(raw, visible, prefs, 'linux'), raw)
        for name in agents:
            self.assertNotIn('summary', raw[name])
            self.assertTrue({'say', 'interrupt'} <= set(raw[name]) & set(sb.ACP_VERBS))
            old = {name: raw[name] + ['summary', 'terminal']}
            shown = fleet_mod.agent_controls(old, features, prefs, 'mac')[name]
            self.assertFalse({'summary', 'terminal', 'model_once', 'relaunch'} & set(shown))
            self.assertEqual(fleet_mod.agent_controls(raw, visible, {}, 'mac')[name], [])
        codex = fleet_mod.agent_controls(raw, [], prefs, 'linux')['codex']
        self.assertFalse({'fresh', 'compact', 'handoff', 'fork', 'interrupt', 'answer'} & set(codex))

    def test_windows_controls_match_the_helper(self):
        with mock.patch.object(sb, 'AGENT_FEATURES', ('antigravity', 'codex_windows')):
            raw = sb.agent_features_map()
        self.assertEqual(set(raw), {'claude', 'codex', 'antigravity'})
        self.assertFalse({'model_once', 'relaunch'} & set(raw['antigravity']))

    def test_new_chat_fields_survive_the_board_and_old_rows_stay_partial(self):
        raw = sb.agent_features_map()
        for key in ('claude', 'codex'):
            self.assertTrue({'new_chat', 'new_model', 'new_effort', 'new_mode', 'new_account',
                             'new_attachments', 'new_worktree'}.issubset(raw[key]))
        for old in ({}, {'claude': ['start', 'attach']}, {'codex': []}):
            self.assertEqual(fleet_mod.agent_controls(old, [], {}, 'linux'), old)
        future = {'sample': ['start', 'new_chat', 'new_model=small', 'new_mode=plan']}
        self.assertEqual(fleet_mod.agent_controls(future, [], {}, 'linux'), future)

    def test_newer_agent_reaches_its_own_start_plan(self):
        import server
        app = object.__new__(server.App)
        app.fleet = mock.Mock(machines={'work': {}}, state={'work': {'agent_features': {
            'sample': ['start', 'new_chat', 'new_account=work', 'new_model=small', 'new_effort=low',
                       'new_mode=plan', 'new_worktree']}}})
        app.feat = mock.Mock()
        app.feat.subs.under.side_effect = lambda name, body: body
        app.feat.subs.person.return_value = {}
        app.feat.later.parse.return_value = None
        body = dict(machine='work', agent='sample', account='work', model='small', mode='plan',
                    effort='low', flags=[['--worktree']], prompt='Check this', folder='sample')
        for origin in ('desktop', 'iPhone'):
            name, plan = app.build_new_plan(body, origin)
            self.assertEqual(name, 'work')
            self.assertEqual(plan['req'], dict({k: v for k, v in body.items() if k != 'machine'}, verb='start', origin=origin))
        for edit in (dict(agent='absent'), dict(model='old'), dict(flags=[['--other']])):
            with self.assertRaises(server.HttpError):
                app.build_new_plan(dict(body, **edit), 'desktop')

    def test_shared_context_stays_with_its_adapter(self):
        with mock.patch.object(sb, 'option', return_value=True), mock.patch.object(sb, 'shared_for_claude', return_value='first'), \
                mock.patch.object(sb, 'shared_for_codex', return_value='second') as second:
            self.assertEqual(sb.shared_context('claude', 'sample'), 'first')
            self.assertEqual(sb.shared_context('codex', 'sample', 'work'), 'second')
            second.assert_called_once_with('sample', 'work')
            self.assertIsNone(sb.shared_context('unknown', 'sample'))

    def test_adapter_account_sources_stay_separate(self):
        with mock.patch.object(sb, 'accounts', return_value=['personal']), mock.patch.object(sb, 'codex_accounts', return_value=['work']):
            self.assertEqual(sb.agent_adapter('claude').start_accounts(), ['personal'])
            self.assertEqual(sb.agent_adapter('codex').start_accounts(), ['work'])
            self.assertIsNone(sb.agent_adapter('antigravity').start_accounts())

    def test_dynamic_acp_agent_appears_with_its_real_capabilities(self):
        class MinimalAcp(sb.AcpAgent):
            id, name, maker, cli, need = 'quill_test', 'Quill', 'Nobody', 'Quill CLI', '1.0.0'
            key, answers = 'quill_chats', None

        sb.ACP_AGENTS['quill_test'] = MinimalAcp()
        try:
            ad = sb.agent_adapter('quill_test')
            self.assertIsInstance(ad, sb.AcpAdapter)
            with mock.patch.object(sb, 'AGENT_FEATURES', tuple(sb.AGENT_FEATURES) + ('quill_test',)):
                fmap = sb.agent_features_map()
            self.assertIn('quill_test', fmap)
            self.assertIn('new_name=Quill', fmap['quill_test'])
            self.assertIn('new_attachments', fmap['quill_test'])
            self.assertNotIn('new_model', fmap['quill_test'])
            self.assertNotIn('model_once', fmap['quill_test'])
            self.assertNotIn('answer', fmap['quill_test'])
            self.assertNotIn('relaunch', fmap['quill_test'])
            self.assertIn('continue', fmap['quill_test'])
        finally:
            sb.ACP_AGENTS.pop('quill_test', None)
            sb.AGENT_ADAPTERS.pop('quill_test', None)
        self.assertEqual(ad.features(), ())

    def test_acp_owns_and_dispatch_use_account_when_agent_field_is_pid(self):
        # Running/ran ACP records store the child process pid in rec['agent'] and the agent id in rec['account'].
        rec = {'sid': '00000000-0000-4000-8000-000000000042', 'agent': 4242, 'account': 'opencode'}
        with mock.patch.object(sb, 'acp_need', return_value=rec):
            self.assertIsNotNone(sb.agent_adapter('opencode').owns(rec['sid'], 100.0))
            self.assertIsNone(sb.agent_adapter('antigravity').owns(rec['sid'], 100.0))
            with mock.patch.object(sb.agent_adapter('opencode'), 'handle', return_value={'ok': True, 'via': 'opencode'}) as m_oc, \
                 mock.patch.object(sb.agent_adapter('antigravity'), 'handle', side_effect=AssertionError('wrong adapter')):
                out = sb.agent_dispatch('busy', {'verb': 'busy', 'sid': rec['sid']}, 100.0)
                self.assertEqual(out, {'ok': True, 'via': 'opencode'})
                m_oc.assert_called_once()

    def test_agent_rows_collects_and_isolates_adapter_failures(self):
        with mock.patch.object(sb, 'list_sessions', return_value=[{'sid': 'c1', 'agent': 'claude'}]), \
             mock.patch.object(sb, 'codex_accounts', return_value=[{'id': 'cx'}]), \
             mock.patch.object(sb, 'codex_rows', return_value=[{'sid': 'x1', 'agent': 'codex'}]), \
             mock.patch.object(sb, 'codex_prune') as m_prune, \
             mock.patch.object(sb, 'acp_rows', return_value=[{'sid': 'a1', 'agent': 'antigravity'}]):
            rows = sb.agent_rows(100.0, {}, [], {}, 50.0, include_acp=True, prune=True)
            self.assertEqual([r['sid'] for r in rows], ['c1', 'x1', 'a1'])
            m_prune.assert_called_once_with(100.0)

            m_prune.reset_mock()
            own = sb.agent_rows(100.0, {}, [], {}, 50.0, include_acp=False, prune=False)
            self.assertEqual([r['sid'] for r in own], ['c1', 'x1'])
            m_prune.assert_not_called()

        with mock.patch.object(sb, 'list_sessions', return_value=[{'sid': 'c1'}]), \
             mock.patch.object(sb, 'codex_accounts', return_value=[{'id': 'cx'}]), \
             mock.patch.object(sb, 'codex_rows', side_effect=RuntimeError('boom')), \
             mock.patch.object(sb, 'acp_rows', return_value=[{'sid': 'a1'}]), \
             mock.patch.object(sb, 'log'):
            failures = []
            rows = sb.agent_rows(100.0, {}, [], {}, 50.0, include_acp=True, prune=True, failures=failures)
            self.assertEqual(failures, ['codex'])
            self.assertEqual([r['sid'] for r in rows], ['c1', 'a1'])

    def test_rpc_routes_folder_check_usage_budget_stop_and_report_through_adapters(self):
        with mock.patch.object(sb.agent_adapter('codex'), 'folder_check', return_value={'ok': True, 'agent': 'codex'}) as m_fc:
            r = sb.rpc({'verb': 'folder_check', 'agent': 'codex', 'folder': 'proj'}, 100.0)
            self.assertEqual(r, {'ok': True, 'agent': 'codex'})
            m_fc.assert_called_once()

        with mock.patch.object(sb, 'req_account', return_value='cx'), \
             mock.patch.object(sb, 'account_agent', return_value='codex'), \
             mock.patch.object(sb.agent_adapter('codex'), 'account_usage', return_value={'ok': True, 'via': 'codex'}) as m_u, \
             mock.patch.object(sb.agent_adapter('codex'), 'budget_stop', return_value={'ok': True, 'stopped': []}) as m_bs:
            self.assertEqual(sb.rpc({'verb': 'account_usage', 'account': 'cx'}, 100.0), {'ok': True, 'via': 'codex'})
            self.assertEqual(sb.rpc({'verb': 'budget_stop', 'account': 'cx'}, 100.0), {'ok': True, 'stopped': []})
            m_u.assert_called_once()
            m_bs.assert_called_once()

        sid = '00000000-0000-4000-8000-000000000099'
        with mock.patch.object(sb, 'acp_need', return_value={'sid': sid, 'account': 'antigravity'}), \
             mock.patch.object(sb.agent_adapter('antigravity'), 'report', return_value={'ok': True, 'text': 'hi', 'at': 1, 'cut': False, 'open': False}) as m_rep:
            self.assertEqual(sb.rpc_report({'sid': sid})['text'], 'hi')
            m_rep.assert_called_once()

    def test_agent_dispatch_routes_all_starts_through_adapters(self):
        with mock.patch.object(sb, 'codex_start', return_value={'ok': True, 'via': 'codex'}) as m_codex, \
             mock.patch.object(sb, 'acp_start', return_value={'ok': True, 'via': 'acp'}) as m_acp:
            r1 = sb.agent_dispatch('start', {'verb': 'start', 'agent': 'codex'}, 100.0)
            self.assertEqual(r1, {'ok': True, 'via': 'codex'})
            m_codex.assert_called_once()

            r2 = sb.agent_dispatch('start', {'verb': 'start', 'agent': 'antigravity'}, 100.0)
            self.assertEqual(r2, {'ok': True, 'via': 'acp'})
            m_acp.assert_called_once()

            with mock.patch.object(sb, 'account_agent', return_value=None), \
                 mock.patch.object(sb.ClaudeAdapter, 'start', return_value={'ok': True}) as start:
                for req in ({'agent': 'claude'}, {}):
                    self.assertEqual(sb.agent_dispatch('start', req, 100.0), {'ok': True})
                    start.assert_called_with(req, 100.0)

    def test_unknown_provider_never_starts_a_default_chat(self):
        with mock.patch.object(sb.ClaudeAdapter, 'start') as start:
            with self.assertRaises(ValueError):
                sb.start_with_agent('missing-provider', {}, 1)
            start.assert_not_called()

    def test_native_adapter_registration_covers_start_list_dispatch_and_controls(self):
        adapter = mock.Mock(spec=sb.AgentAdapter)
        adapter.verbs = ('test_action',)
        adapter.features.return_value = ('start', 'test_action')
        adapter.rows.return_value = [{'sid': 'target'}]
        adapter.owns.return_value = {'sid': 'target'}
        with mock.patch.dict(sb.AGENT_ADAPTERS, {'sample': adapter}, clear=True):
            self.assertEqual(sb.agent_features_map()['sample'], ['start', 'test_action'])
            self.assertEqual(sb.agent_rows(1, [], [], {}, {}, include_acp=False), [{'sid': 'target'}])
            sb.agent_dispatch('start', {'agent': 'sample'}, 1)
            adapter.start.assert_called_once()
            sb.agent_dispatch('test_action', {'sid': 'target'}, 1)
            adapter.handle.assert_called_once()

    def test_claude_jobs_keep_lazy_lookup(self):
        adapter = sb.agent_adapter('claude')
        probe = mock.Mock()
        with mock.patch.object(sb, 'rpc_jobs', return_value={'ok': True}) as run:
            adapter.start({}, 1)
            run.assert_called_once_with('start', {}, 1, None)
            adapter.handle('resume', {}, 2, probe)
            run.assert_called_with('resume', {}, 2, probe)
            probe.assert_not_called()

    def test_capability_inventory_matches_helpers(self):
        path = ROOT / 'docs/features/agent-controls.md'
        if not path.is_file():
            self.skipTest('Capability inventory is absent from this export')
        block = path.read_text(encoding='utf-8').split('| Runtime | Advertised controls |', 1)[1].split('\n\n', 1)[0]
        rows = [line.strip('|').split('|') for line in block.splitlines() if line.startswith('| ')]
        documented = {name.strip(): controls.strip().split(', ') for name, controls in rows}
        enabled = set(fleet_mod.ACP) | {'agy_pick', 'model_once', 'fork', 'codex_fork', 'codex_fresh'}
        enabled.update(info['feature'] for info in fleet_mod.ACP.values())
        with mock.patch.object(sb, 'AGENT_FEATURES', enabled):
            raw = sb.agent_features_map()
        self.assertEqual(len(rows), len(raw))
        self.assertEqual(documented, raw)
        for platform in ('mac', 'linux', 'windows'):
            shown = fleet_mod.agent_controls(raw, enabled, dict.fromkeys(fleet_mod.ACP, True), platform)
            for name, controls in shown.items():
                self.assertLessEqual(set(controls), set(documented[name]))
                if platform == 'windows' and name in fleet_mod.NOT_WINDOWS:
                    self.assertEqual(controls, [])

    def test_fleet_clean_agent_features_sanitizes_input(self):
        cleaned = fleet_mod.Fleet._clean_agent_features({
            'claude': ['fresh', 123, 'fork'],
            'codex': ['fresh', 'handoff'],
            'bad': 'not-a-list',
            '': ['ignored'],
        })
        self.assertEqual(cleaned, {
            'claude': ['fresh', 'fork'],
            'codex': ['fresh', 'handoff'],
        })

    def test_browse_query_filters_acp_and_dynamic_agent_without_hardcoding(self):
        import features as features_mod
        br = object.__new__(features_mod.Browse)
        br.lock = mock.MagicMock()
        br.idx = {}
        br.app = mock.MagicMock()
        br.app.feat.started.hider.return_value = lambda k, r: False
        br.app.feat.subs = None
        br.rows = lambda: [
            {'key': 'm:a1', 'machine': 'm', 'label': 'M', 'sid': 'a1', 'title': 'Agy chat', 'state': 'quiet', 'last': 20, 'agent': 'antigravity'},
            {'key': 'm:q1', 'machine': 'm', 'label': 'M', 'sid': 'q1', 'title': 'Quill chat', 'state': 'quiet', 'last': 10, 'agent': 'quill'},
        ]
        res_agy = br.query({'agent': ['antigravity']})
        self.assertEqual([r['sid'] for r in res_agy['rows']], ['a1'])
        res_quill = br.query({'agent': ['quill']})
        self.assertEqual([r['sid'] for r in res_quill['rows']], ['q1'])
        with self.assertRaisesRegex(ValueError, 'unknown agent'):
            br.query({'agent': ['not_present_agent']})


if __name__ == '__main__':
    unittest.main()
