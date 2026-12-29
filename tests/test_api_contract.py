"""API contract drift tests for #211: fail when a route, response field, or client type changes without docs/api/schema.json."""
import json, sys, unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'scripts'))
import api_spec  # noqa: E402


class ApiContractTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.saved = json.loads(api_spec.SCHEMA_PATH.read_text(encoding='utf-8'))
        cls.fixtures = json.loads(api_spec.FIXTURES_PATH.read_text(encoding='utf-8'))

    def test_routes_match_server_code(self):
        live_routes = api_spec.extract_routes()
        saved_routes = self.saved.get('routes') or {}
        added = sorted(set(live_routes) - set(saved_routes))
        removed = sorted(set(saved_routes) - set(live_routes))
        self.assertEqual(
            (added, removed),
            ([], []),
            f'Server routes drifted from docs/api/schema.json (added={added}, removed={removed}). '
            'Run python3 scripts/api_spec.py --write.',
        )
        self.assertEqual(live_routes, saved_routes)

    def test_live_server_responses_match_schema(self):
        live = api_spec.probe_live_replies()
        saved = self.saved.get('responses') or {}
        self.assertEqual(
            set(live.keys()),
            set(saved.keys()),
            'Probed endpoint list drifted from docs/api/schema.json.',
        )
        for endpoint, fields in saved.items():
            self.assertEqual(
                live[endpoint],
                fields,
                f'Response fields for {endpoint} drifted from docs/api/schema.json. '
                'Run python3 scripts/api_spec.py --write.',
            )

    def test_operations_and_uncovered_paths(self):
        schema = api_spec.build_schema()
        self.assertEqual(schema, self.saved)
        ops = schema['operations']
        self.assertEqual(ops['POST /api/schedules']['body']['rule']['tz'], 'str')
        self.assertEqual(ops['POST /api/master/<mid>/checks']['body']['worker'], 'str')
        self.assertEqual(ops['GET /api/transcript/<id>/<sid>']['response']['items'], 'list')
        self.assertTrue(all(o['version'] >= 1 for o in ops.values()))
        self.assertEqual(self.fixtures, api_spec.build_fixtures())

    def test_probes_cover_common_actions_and_nonstandard_replies(self):
        ops = self.saved['operations']
        self.assertEqual(self.saved['uncovered_paths'], [])
        receipt = ops['POST /api/start-receipt']
        self.assertTrue(receipt['observed'])
        self.assertEqual(receipt['body']['start'], ops['POST /api/new']['body'])
        self.assertEqual(receipt['response'], {'ok': 'bool'})
        self.assertEqual(receipt['optional_response_fields'], {'machine': 'str', 'job': 'str'})
        for name, field in [('new', 'job'), ('message', 'job'), ('action', 'ok'), ('upload', 'path'),
                            ('subchats', 'id'), ('voice_plan', 'sdp'), ('remote_run', 'run_id'),
                            ('shared_files/note', 'ok'), ('shared_files/undo', 'restored')]:
            observed = ops['POST /api/' + name]
            self.assertTrue(observed['observed'], name)
            self.assertIn(field, observed['response'], name)
        self.assertEqual(ops['GET /api/provider-icon']['response']['content_type'], 'image/png')
        self.assertEqual(ops['POST /api/master/<mid>/answer']['response']['status'], 409)
        self.assertIn('notes[].conflicts', ops['GET /api/project_notes']['optional_response_fields'])
        self.assertIn('schedule.hold_reason', ops['GET /api/schedules/<sch>']['optional_response_fields'])

    def test_failed_or_incomplete_calls_do_not_document_success(self):
        for response in (None, {}, {'ok': False}, {'need': 'busy'}, {'job': 'example'},
                         {'ok': True}, {'ok': True, 'job': ' '}, {'ok': True, 'job': 1}):
            with self.assertRaises(ValueError):
                api_spec.collect([('POST /api/message', lambda: response)])

    def test_probes_ignore_external_config_paths(self):
        import os
        from unittest.mock import patch

        def inspect(tmp, http):
            for key in ('SWITCHBOARD_CONFIG_DIR', 'SWITCHBOARD_STATE_DIR', 'SWITCHBOARD_NODE_CONFIG'):
                self.assertIn(tmp, Path(os.environ[key]).parents)
            sys.path.insert(0, str(tmp))

        original = sys.path.copy()
        with patch.dict(os.environ, SWITCHBOARD_NODE_CONFIG='outside'), patch.object(api_spec, '_probe', inspect):
            api_spec.probe_live_replies()
            self.assertEqual(os.environ['SWITCHBOARD_NODE_CONFIG'], 'outside')
            self.assertEqual(sys.path, original)

    def test_wrong_nested_list_element_cannot_hide_behind_another_struct(self):
        from unittest.mock import patch
        original = Path.read_text
        def changed(path, *args, **kwargs):
            text = original(path, *args, **kwargs)
            if path.name == 'api.rs':
                text = text.replace('pub sessions: Vec<ApiSession>', 'pub sessions: Vec<String>')
                text += '\nstruct Other { pub sessions: Vec<ApiSession> }'
            return text
        with patch.object(Path, 'read_text', changed):
            errors = api_spec.check_client_types()
        self.assertTrue(any('ApiMachine.sessions' in e for e in errors), errors)

    def test_rust_swift_and_kotlin_clients_match_contract(self):
        skipped = {}
        errs = api_spec.check_client_types(skipped=skipped)
        checked = set(api_spec.CLIENT_CONTRACTS) - set(skipped)
        self.assertIn('rust', checked, f'Rust client must always be checked (skipped={skipped})')
        self.assertEqual(errs, [], 'Client wire types drifted:\n' + '\n'.join(errs))

    def test_missing_client_tree_is_skipped_with_reason_while_others_are_checked(self):
        import tempfile
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / 'native').mkdir()
            (root / 'native' / 'a.rs').write_text('pub struct M { pub online: String }\n', encoding='utf-8')
            specs = {
                'rust': {'files': ['native/a.rs'], 'fields': ['online']},
                'swift': {'files': ['ios/Fleet.swift'], 'fields': ['online']},
                'kotlin': {'files': ['android-native/Fleet.kt'], 'fields': ['online']},
            }
            skipped = {}
            errs = api_spec.check_client_types(contracts=specs, root=root, skipped=skipped)
            self.assertIn('swift', skipped)
            self.assertIn('ios/', skipped['swift'])
            self.assertIn('kotlin', skipped)
            self.assertIn('android-native/', skipped['kotlin'])
            self.assertEqual(len(errs), 1, errs)
            self.assertIn('rust:', errs[0])

    def test_client_type_checker_catches_wrong_field_types(self):
        import tempfile
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / 'a.rs').write_text('pub struct M { pub online: String, pub machines: String }\n', encoding='utf-8')
            (root / 'a.swift').write_text('struct M { var online: String; var machines: Int }\n', encoding='utf-8')
            (root / 'a.kt').write_text('data class M(val online: Int, val machines: String)\n', encoding='utf-8')
            bad = {
                'rust': {'files': ['a.rs'], 'fields': ['online', 'machines']},
                'swift': {'files': ['a.swift'], 'fields': ['online', 'machines']},
                'kotlin': {'files': ['a.kt'], 'fields': ['online', 'machines']},
            }
            errs = api_spec.check_client_types(contracts=bad, root=root)
            self.assertEqual(len(errs), 6, errs)

    def test_compatibility_rule_and_design_fixtures_cover_all_states(self):
        self.assertIn('Additive', self.saved.get('compatibility_rule', ''))
        board = self.fixtures['sessions_board']
        machines = board['machines']
        self.assertTrue(any(m['online'] for m in machines))
        self.assertTrue(any(not m['online'] for m in machines))
        sessions = [s for m in machines for s in m['sessions']]
        statuses = {s['status'] for s in sessions}
        for need in ('waiting', 'busy', 'idle', 'stopped'):
            self.assertIn(need, statuses)
        self.assertTrue(any(s.get('stalled') for s in sessions))
        self.assertTrue(any(s.get('held') for s in sessions))
        self.assertTrue(any(s.get('parent') for s in sessions))
        self.assertTrue(any(s.get('cache_until') for s in sessions))
        self.assertIn('shared_files', self.fixtures)
        self.assertIn('project_notes', self.fixtures)
        self.assertIn('errors', self.fixtures)


if __name__ == '__main__':
    unittest.main()
