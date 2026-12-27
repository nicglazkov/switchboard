"""Tests that one failing optional field in sb.py's `list` RPC never hides the computer or its chats."""
import os
import shutil
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'agent'))
import sb  # noqa: E402


class ListResilienceTests(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix='sb-list-safe-')).resolve()
        self.home = self.tmp / 'home'
        self.sb_home = self.home / '.switchboard'
        self.home.mkdir()
        self.sb_home.mkdir()
        self._old_sb_home = sb.SB_HOME
        self._old_env = {k: os.environ.get(k) for k in ('HOME', 'SWITCHBOARD_HUB_URL', 'SWITCHBOARD_NODE_CONTROL')}
        os.environ['HOME'] = str(self.home)
        os.environ['SWITCHBOARD_HUB_URL'] = 'http://127.0.0.1:1'
        os.environ['SWITCHBOARD_NODE_CONTROL'] = '127.0.0.1:1'
        sb.SB_HOME = self.sb_home

    def tearDown(self):
        sb.SB_HOME = self._old_sb_home
        for k, v in self._old_env.items():
            if v is None:
                os.environ.pop(k, None)
            else:
                os.environ[k] = v
        shutil.rmtree(self.tmp, ignore_errors=True)

    def test_list_succeeds_when_optional_fields_raise(self):
        now = 1_700_000_000.0
        sample = [{'sid': '11111111-2222-3333-4444-555555555555', 'title': 'Keep me listed'}]
        with mock.patch.object(sb, 'list_sessions', return_value=list(sample)), \
             mock.patch.object(sb, 'remember_identity', side_effect=OSError('config locked')), \
             mock.patch.object(sb, 'machine_root', side_effect=OSError('stale mount')), \
             mock.patch.object(sb, '_home_work', side_effect=OSError('home unreadable')), \
             mock.patch.object(sb, 'claude_version', side_effect=RuntimeError('probe boom')), \
             mock.patch.object(sb, 'codex_version', side_effect=RuntimeError('codex boom')), \
             mock.patch.object(sb, 'latest_limits', side_effect=ValueError('bad limits')), \
             mock.patch.object(sb, 'account_view', side_effect=OSError('usage locked')), \
             mock.patch.object(sb, 'launcher_status', side_effect=OSError('queue locked')), \
             mock.patch.object(sb, 'with_free', side_effect=OSError('ram boom')), \
             mock.patch.object(sb, 'awake_status', side_effect=OSError('awake locked')), \
             mock.patch.object(sb, 'accounts_wire', side_effect=OSError('keychain boom')), \
             mock.patch.object(sb, 'acp_or_nothing', return_value={}), \
             mock.patch.object(sb, 'setup_or_nothing', return_value={}), \
             mock.patch.object(sb, 'models_or_none', return_value=None), \
             mock.patch.object(sb, 'compact_or_none', return_value=None), \
             mock.patch.object(sb, 'setup_issues', return_value=[]):
            res = sb.rpc({'verb': 'list'}, now, agents=[])
        self.assertTrue(res['ok'], res)
        self.assertEqual([s['sid'] for s in res['sessions']], ['11111111-2222-3333-4444-555555555555'])
        self.assertIsNone(res['root'])
        self.assertIsNone(res['home_work'])
        self.assertIsNone(res['limits'])
        self.assertIsNone(res['account'])
        self.assertEqual(res['accounts'], [])
        self.assertNotIn('awake_state', res)

    def test_accounts_wire_drops_only_the_broken_account(self):
        now = 1_700_000_000.0
        good = {'id': 'default', 'name': 'Default', 'agent': 'claude', 'default': True}
        bad = {'id': 'broken-acct', 'name': 'Broken', 'agent': 'codex'}
        good2 = {'id': 'work', 'name': 'Work', 'agent': 'claude'}

        def fake_wire(a, _now):
            if a['id'] == 'broken-acct':
                raise OSError('keychain refused')
            return {'id': a['id'], 'name': a['name']}

        with mock.patch.object(sb, 'all_accounts', return_value=[good, bad, good2]), \
             mock.patch.object(sb, 'accounts_load', return_value={'accounts': [bad, good2]}), \
             mock.patch.object(sb, 'account_wire', side_effect=fake_wire):
            out = sb.accounts_wire(now)
        self.assertEqual([a['id'] for a in out], ['default', 'work'])


if __name__ == '__main__':
    unittest.main()
