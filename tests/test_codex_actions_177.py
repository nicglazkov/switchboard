"""Tests for Codex missing actions, Switchboard tools from Codex, and Auto computer pick (#177)."""
import json
import os
import shutil
import stat
import sys
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'agent'))
sys.path.insert(0, str(ROOT / 'server'))
import features as features_mod  # noqa: E402
import sb  # noqa: E402

SID1 = '11111111-2222-3333-4444-555555555555'


class CodexActions177Tests(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix='sb-codex177-test-')).resolve()
        self.home = self.tmp / 'home'
        self.claude_dir = self.home / 'Claude'
        self.proj = self.claude_dir / 'app'
        self.sb_home = self.home / '.switchboard'
        self.proj.mkdir(parents=True)
        self.sb_home.mkdir(parents=True)
        self._old_sb_home = sb.SB_HOME
        self._old_env = {k: os.environ.get(k) for k in ('HOME', 'SWITCHBOARD_HUB_URL', 'SWITCHBOARD_NODE_CONTROL')}
        os.environ['HOME'] = str(self.home)
        os.environ['SWITCHBOARD_HUB_URL'] = 'http://127.0.0.1:1'
        os.environ['SWITCHBOARD_NODE_CONTROL'] = '127.0.0.1:1'
        sb.SB_HOME = self.sb_home
        self._patches = [
            mock.patch.object(sb, 'machine_root', return_value=self.claude_dir),
            mock.patch.object(sb, 'user_home', return_value=self.home),
        ]
        for p in self._patches:
            p.start()

        # Synthetic Codex transcript with a synthetic key-like token to verify masking
        self.fake_tok = 'sk-' + 'ant-api03-' + 'z' * 28
        self.tp = self.tmp / 'codex-rollout.jsonl'
        rows = [
            {'type': 'session_meta', 'payload': {'id': SID1, 'cwd': str(self.proj)}},
            {'type': 'event_msg', 'payload': {'type': 'user_message', 'message': 'Fix billing retries'}},
            {'type': 'event_msg', 'payload': {'type': 'agent_message', 'message': f'Updated retry backoff; never log {self.fake_tok}'}},
        ]
        self.tp.write_text('\n'.join(json.dumps(r) for r in rows) + '\n', encoding='utf-8')
        self.rec = {
            'sid': SID1, 'run': 'run-1', 'account': 'codex-work',
            'cwd': str(self.proj), 'name': 'Billing retries', 'opts': {'model': 'gpt-5.3', 'effort': 'high'},
        }

    def tearDown(self):
        for p in reversed(self._patches):
            p.stop()
        sb.SB_HOME = self._old_sb_home
        for k, v in self._old_env.items():
            if v is None:
                os.environ.pop(k, None)
            else:
                os.environ[k] = v
        shutil.rmtree(self.tmp, ignore_errors=True)

    def test_codex_handoff_fresh_compact_and_tail(self):
        launched = []
        stopped = []

        def fake_launch(rec, now, runner=None, wait_sid=10.0, jid=None):
            launched.append(rec)
            return {'ok': True, 'job': 'abcdef012345'}

        with mock.patch.object(sb, 'codex_files', return_value={SID1: {'path': self.tp, 'home': str(self.tmp), 'size': self.tp.stat().st_size}}), \
             mock.patch.object(sb, 'any_account', return_value={'id': 'codex-work', 'agent': 'codex'}), \
             mock.patch.object(sb, 'codex_exe', return_value='/usr/bin/codex'), \
             mock.patch.object(sb, 'codex_tmux', return_value='/usr/bin/tmux'), \
             mock.patch.object(sb, 'codex_launch', side_effect=fake_launch), \
             mock.patch.object(sb, 'codex_stop_run', side_effect=lambda run, _r: stopped.append(run) or True), \
             mock.patch.object(sb, '_uncommitted_count', return_value=(0, False)):

            with mock.patch.object(sb, 'codex_status_now', return_value='waiting'):
                with self.assertRaisesRegex(ValueError, 'Terminal'):
                    sb.rpc_codex('resume', {'relaunch': True, 'prompt': 'yes'}, 1000.0, self.rec, alive={'run-1'})
            self.assertFalse(stopped or launched)

            # 1. tail returns masked transcript excerpt
            t = sb.rpc_codex('tail', {'sid': SID1}, 1000.0, self.rec, alive=set())
            self.assertTrue(t['ok'])
            self.assertIn('Fix billing retries', t['text'])
            self.assertNotIn(self.fake_tok, t['text'])

            # 2. handoff writes 0600 masked note and returns job
            h = sb.rpc_codex('handoff', {'sid': SID1, 'close': True}, 1000.0, self.rec, alive={'run-1'})
            self.assertTrue(h['ok'])
            self.assertIn('job', h)
            hp = sb.handoff_path(SID1)
            self.assertTrue(hp.is_file())
            if os.name != 'nt':
                self.assertEqual(stat.S_IMODE(hp.stat().st_mode), 0o600)
            self.assertNotIn(self.fake_tok, hp.read_text(encoding='utf-8'))
            self.assertEqual(stopped, ['run-1'])

            # 3. handoff_text returns note and carry options
            ht = sb.rpc_codex('handoff_text', {'sid': SID1}, 1000.0, self.rec, alive=set())
            self.assertTrue(ht['ok'])
            self.assertEqual(ht['carry']['model'], 'gpt-5.3')
            self.assertNotIn(self.fake_tok, ht['text'])

            # 4. fresh launches a new Codex chat referencing the handoff note and carries held prompt
            fr = sb.rpc_codex('fresh', {'sid': SID1, 'held': 'Run pytest next'}, 1000.0, self.rec, alive=set())
            self.assertTrue(fr['ok'])
            self.assertEqual(len(launched), 1)
            self.assertIn('Run pytest next', launched[0]['prompt'])
            self.assertEqual(launched[0]['opts']['model'], 'gpt-5.3')

            # 5. compact combines pieces and starts a new Codex chat
            cp = sb.rpc_codex('compact', {'sid': SID1, 'pieces': ['Part one summary', f'Part two {self.fake_tok}']}, 1000.0, self.rec, alive=set())
            self.assertTrue(cp['ok'])
            self.assertEqual(len(launched), 2)
            self.assertNotIn(self.fake_tok, hp.read_text(encoding='utf-8'))

    def test_codex_compact_keeps_server_dict_pieces_and_thread_piece_reads_codex(self):
        launched = []
        with mock.patch.object(sb, 'codex_find', return_value=self.rec), \
             mock.patch.object(sb, 'codex_files', return_value={SID1: {'path': self.tp, 'home': str(self.tmp), 'size': self.tp.stat().st_size}}), \
             mock.patch.object(sb, 'any_account', return_value={'id': 'codex-work', 'agent': 'codex'}), \
             mock.patch.object(sb, 'codex_exe', return_value='/usr/bin/codex'), \
             mock.patch.object(sb, 'codex_tmux', return_value='/usr/bin/tmux'), \
             mock.patch.object(sb, 'codex_launch', side_effect=lambda rec, *_a, **_kw: launched.append(rec) or {'ok': True, 'job': 'abcdef012345'}):
            piece = sb.thread_piece(SID1)
            self.assertEqual(piece['sid'], SID1)
            self.assertEqual(piece['kind'], 'condensed')
            self.assertIn('Fix billing retries', piece['text'])
            self.assertNotIn(self.fake_tok, piece['text'])

            # Server _compact_steps sends a list of dicts, not bare strings
            pieces = [
                {'sid': SID1, 'title': 'Billing part 1', 'kind': 'handoff', 'text': 'Finished retry backoff.', 'directives': ['Keep tests fast'], 'started': 1000.0},
                {'sid': SID1, 'title': 'Billing part 2', 'kind': 'condensed', 'text': f'Next: add jitter without {self.fake_tok}', 'directives': [], 'started': 2000.0},
            ]
            cp = sb.rpc_codex('compact', {'sid': SID1, 'pieces': pieces}, 1000.0, self.rec, alive=set())
            self.assertTrue(cp['ok'])
            body = sb.handoff_path(SID1).read_text(encoding='utf-8')
            self.assertIn('Finished retry backoff.', body)
            self.assertIn('Next: add jitter', body)
            self.assertIn('Keep tests fast', body)
            self.assertNotIn(self.fake_tok, body)

    def test_codex_fresh_refuses_unknown_alive_external_file_and_signed_out_before_stop(self):
        stopped = []
        with mock.patch.object(sb, 'codex_alive', return_value=sb._NoRuns()):
            with self.assertRaises(sb.RpcError):
                sb.rpc_codex('fresh', {'sid': SID1}, 1000.0, self.rec, alive=None)
            with self.assertRaises(sb.RpcError):
                sb.rpc_codex('handoff', {'sid': SID1, 'close': True}, 1000.0, self.rec, alive=None)

        # User-owned Codex file without a Switchboard account must never fall back to a Claude account
        file_rec = {'sid': SID1, 'file': str(self.tp), 'cwd': str(self.proj), 'account': None}
        with self.assertRaises(ValueError) as ctx:
            sb.rpc_codex('fresh', {'sid': SID1}, 1000.0, file_rec, alive=set())
        self.assertIn('your own Codex', str(ctx.exception))

        # Running chat must check sign-in BEFORE calling codex_stop_run
        with mock.patch.object(sb, 'any_account', return_value={'id': 'codex-work', 'agent': 'codex'}), \
             mock.patch.object(sb, 'codex_exe', return_value='/usr/bin/codex'), \
             mock.patch.object(sb, 'codex_tmux', return_value='/usr/bin/tmux'), \
             mock.patch.object(sb, 'need_signed_in', side_effect=sb.RpcError('signed out')), \
             mock.patch.object(sb, 'codex_stop_run', side_effect=lambda run, _r: stopped.append(run) or True):
            with self.assertRaises(sb.RpcError):
                sb.rpc_codex('fresh', {'sid': SID1}, 1000.0, self.rec, alive={'run-1'})
        self.assertEqual(stopped, [])

        # Handoff with close=True must fail if the running chat could not be stopped
        with mock.patch.object(sb, 'codex_files', return_value={}), \
             mock.patch.object(sb, 'codex_stop_run', return_value=False):
            with self.assertRaises(sb.RpcError):
                sb.rpc_codex('handoff', {'sid': SID1, 'close': True}, 1000.0, self.rec, alive={'run-1'})

    def test_codex_tools_include_run_on_check_and_library(self):
        for needed in ('machines', 'run_on', 'check', 'tasks', 'stop_task', 'continue_on', 'library', 'usage', 'user_todo', 'start_chat', 'tell_chat'):
            self.assertIn(needed, sb.CODEX_TOOLS)

    def test_auto_picks_online_computer_with_codex_ready(self):
        snap_machines = [
            {
                'name': 'laptop', 'label': 'Laptop', 'online': True, 'os': 'macos',
                'features': ['codex'], 'agent_setup': {'codex': {'here': False}},
                'accounts': [], 'sessions': [],
            },
            {
                'name': 'studio', 'label': 'Studio', 'online': True, 'os': 'macos',
                'features': ['codex'], 'agent_setup': {'codex': {'here': True}},
                'accounts': [{'id': 'codex-work', 'agent': 'codex', 'signed_in': True}],
                'sessions': [],
            },
        ]
        app = SimpleNamespace(
            state_dir=self.tmp,
            fleet=SimpleNamespace(snapshot=lambda: {'machines': snap_machines}),
            _account_need=lambda a: None if a.get('signed_in') else 'sign_in',
            _label=lambda m: m.title(),
            prefs=lambda: {'codex': True},
            options=lambda: {},
        )
        cfg = self.tmp / 'auto.json'
        (self.tmp / 'caps.json').write_text(json.dumps({
            'laptop': {'at': 1000.0, 'caps': {'folders': ['app']}},
            'studio': {'at': 1000.0, 'caps': {'folders': ['app']}},
        }), encoding='utf-8')
        cfg.write_text(json.dumps({'laptop': True, 'studio': True}), encoding='utf-8')
        auto = features_mod.Auto(app, cfg, Exception)
        picked = auto.route('Run the build and tests', folder='app', agent='codex')
        self.assertEqual(picked['machine'], 'studio')
        self.assertEqual(picked['by'], 'rules')


if __name__ == '__main__':
    unittest.main()
