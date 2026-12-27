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

    def test_rust_swift_and_kotlin_clients_match_contract(self):
        errs = api_spec.check_client_types()
        self.assertEqual(errs, [], 'Client wire types drifted:\n' + '\n'.join(errs))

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
