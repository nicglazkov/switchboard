"""Tests for Codex chat view, History agent filtering, and search (#174)."""
import json
import sys
import unittest
from pathlib import Path
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'agent'))
sys.path.insert(0, str(ROOT / 'server'))
import features as features_mod  # noqa: E402
import sb  # noqa: E402


class CodexComplete174Tests(unittest.TestCase):
    def test_codex_items_emits_tools_code_changes_and_model_marker(self):
        lines = [
            (0, json.dumps({'type': 'turn_context', 'payload': {'model': 'gpt-5.2', 'effort': 'medium'}}).encode()),
            (10, json.dumps({'type': 'event_msg', 'payload': {'type': 'user_message', 'message': 'Fix login'}}).encode()),
            (20, json.dumps({'type': 'response_item', 'payload': {'type': 'function_call', 'call_id': 'c1', 'name': 'shell_command', 'arguments': json.dumps({'command': 'pytest'})}}).encode()),
            (30, json.dumps({'type': 'response_item', 'payload': {'type': 'function_call_output', 'call_id': 'c1', 'output': '1 passed'}}).encode()),
            (40, json.dumps({'type': 'event_msg', 'payload': {'type': 'patch_apply_end', 'call_id': 'p1', 'success': True, 'changes': {'src/login.py': {'type': 'update', 'unified_diff': '@@ -1,1 +1,1 @@\n-old\n+new\n'}}}}).encode()),
            (50, json.dumps({'type': 'turn_context', 'payload': {'model': 'gpt-5.3', 'effort': 'high'}}).encode()),
            (60, json.dumps({'type': 'event_msg', 'payload': {'type': 'agent_message', 'message': 'Done.'}}).encode()),
        ]
        items = sb.codex_items(lines, style='events')
        kinds = [i['k'] for i in items]
        self.assertIn('user', kinds)
        self.assertIn('tool', kinds)
        self.assertIn('result', kinds)
        self.assertIn('text', kinds)
        notes = [i for i in items if i['k'] == 'note' and i.get('what') == 'model']
        self.assertEqual(len(notes), 1)
        self.assertIn('gpt-5.3', notes[0]['text'])
        self.assertIn('high', notes[0]['text'])
        # Patch result carries diff lines
        patches = [i for i in items if i['k'] == 'result' and i.get('patch')]
        self.assertTrue(patches)

    def test_browse_query_filters_by_agent_claude_and_codex(self):
        app = SimpleNamespace(
            feat=SimpleNamespace(started=SimpleNamespace(hider=lambda: (lambda _k, _r=None: False))),
            fleet=SimpleNamespace(snapshot=lambda: {'machines': []}),
            state_dir=Path('/tmp'),
        )
        b = features_mod.Browse(app, threads=None)
        b.rows = lambda: [
            {'key': 'studio:1', 'machine': 'studio', 'sid': '1', 'label': 'Studio', 'title': 'A', 'folder': 'app', 'agent': 'claude', 'state': 'stopped', 'last': 200},
            {'key': 'studio:2', 'machine': 'studio', 'sid': '2', 'label': 'Studio', 'title': 'B', 'folder': 'app', 'agent': 'codex', 'state': 'stopped', 'last': 300},
        ]
        all_rows = b.query({})['rows']
        self.assertEqual(len(all_rows), 2)
        codex_only = b.query({'agent': ['codex']})['rows']
        self.assertEqual([r['sid'] for r in codex_only], ['2'])
        claude_only = b.query({'agent': ['claude']})['rows']
        self.assertEqual([r['sid'] for r in claude_only], ['1'])
        by_text = b.query({'q': ['codex']})['rows']
        self.assertEqual([r['sid'] for r in by_text], ['2'])


if __name__ == '__main__':
    unittest.main()
