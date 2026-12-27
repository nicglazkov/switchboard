"""Tests for per-agent helper adapters and per-agent feature capabilities (#173)."""
import sys
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'agent'))
sys.path.insert(0, str(ROOT / 'server'))
import fleet as fleet_mod  # noqa: E402
import sb  # noqa: E402


class AgentAdapters173Tests(unittest.TestCase):
    def test_adapters_register_every_agent_behind_one_interface(self):
        for name in ('claude', 'codex', 'antigravity', 'opencode', 'copilot'):
            ad = sb.agent_adapter(name)
            self.assertIsNotNone(ad, f'missing adapter for {name}')
            self.assertIsInstance(ad, sb.AgentAdapter)
            self.assertEqual(ad.name, name)
            self.assertTrue(ad.features())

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
            self.assertNotIn('terminal', fmap[acp])

    def test_agent_dispatch_routes_codex_and_acp_and_leaves_claude_default(self):
        with mock.patch.object(sb, 'codex_start', return_value={'ok': True, 'via': 'codex'}) as m_codex, \
             mock.patch.object(sb, 'acp_start', return_value={'ok': True, 'via': 'acp'}) as m_acp:
            r1 = sb.agent_dispatch('start', {'verb': 'start', 'agent': 'codex'}, 100.0)
            self.assertEqual(r1, {'ok': True, 'via': 'codex'})
            m_codex.assert_called_once()

            r2 = sb.agent_dispatch('start', {'verb': 'start', 'agent': 'antigravity'}, 100.0)
            self.assertEqual(r2, {'ok': True, 'via': 'acp'})
            m_acp.assert_called_once()

            r3 = sb.agent_dispatch('start', {'verb': 'start', 'agent': 'claude'}, 100.0)
            self.assertIsNone(r3)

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


if __name__ == '__main__':
    unittest.main()
