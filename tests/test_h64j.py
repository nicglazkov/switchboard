"""Codex helper recovery, transcript and hook regressions."""
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest import mock

from tests.helpers import fresh_sb


class CodexRecovery(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.sb = fresh_sb(self.root)

    def test_probe_recovers_incomplete_cache(self):
        sb = self.sb
        exe = str(self.root / 'codex')
        Path(exe).touch()
        cache = {'v': 2, 'exes': {exe: {'mtime': os.stat(exe).st_mtime, 'at': 1}}}
        with mock.patch.object(sb, '_jget', return_value=cache), mock.patch.object(sb.subprocess, 'run') as run:
            run.return_value = mock.Mock(returncode=0, stdout='codex-cli 1.2.3')
            self.assertEqual(sb._codex_probe(exe, now=5000), '1.2.3')

    def test_missing_version_and_known_failed_probe_are_distinct(self):
        sb = self.sb
        exe = str(self.root / 'codex')
        Path(exe).touch()
        entry = {'mtime': os.stat(exe).st_mtime, 'at': 100, 'version': None}
        cache = {'v': 2, 'exes': {exe: entry}}
        with mock.patch.object(sb, '_jget', return_value=cache), mock.patch.object(sb.subprocess, 'run') as run:
            self.assertIsNone(sb._codex_probe(exe, now=101))
            run.assert_not_called()
            sb._CODEX_PROBE.clear()
            del entry['version']
            run.return_value = mock.Mock(returncode=0, stdout='codex-cli 1.2.3')
            self.assertEqual(sb._codex_probe(exe, now=101), '1.2.3')

    def test_selected_node_precedes_old_node_even_when_already_on_path(self):
        env = {'PATH': os.pathsep.join(['old', 'selected', 'other'])}
        for _ in range(2):
            self.sb._codex_path_env(env, os.path.join('selected', 'codex'))
        self.assertEqual(env['PATH'].split(os.pathsep), ['selected', 'old', 'other'])

    def test_unreadable_socket_is_unknown(self):
        sb = self.sb
        with mock.patch.object(sb, 'IS_WIN', False), mock.patch.object(sb, 'codex_dir', return_value=self.root), \
                mock.patch.object(Path, 'lstat', side_effect=PermissionError()):
            with self.assertRaises(sb.RpcError):
                sb.sure_codex(sb.codex_alive())

    def test_metadata_survives_missing_prompt(self):
        tp = self.root / 'rollout.jsonl'
        tp.write_text(json.dumps({'type': 'session_meta', 'payload': {
            'source': 'exec', 'history_mode': 'paginated', 'cwd': str(self.root)}}), encoding='utf-8')
        info = self.sb.codex_head(tp)
        self.assertTrue(info['script'])
        self.assertEqual(info['style'], 'items')
        self.assertEqual(info['cwd'], str(self.root))

    def test_failed_turn_is_closed_unless_retrying(self):
        def event(t, **kw):
            return json.dumps(dict(type='event_msg', payload=dict(type=t, **kw))).encode()
        start = event('turn_started')
        for t in ('turn_failed', 'error'):
            self.assertFalse(self.sb.codex_working([start, event(t)], 'events'))
            self.assertTrue(self.sb.codex_working([start, event(t, will_retry=True)], 'events'))

    def test_delayed_hook_does_not_close_newer_chat(self):
        sb = self.sb
        old, new = '10000000-1111-2222-3333-444444444444', '20000000-1111-2222-3333-444444444444'
        path = sb._codex_ext_path(new)
        sb._jput(path, dict(sid=new, pid=123, hook_at=20, status='busy'))
        with mock.patch.object(sb, 'codex_account_of_home', return_value='test'), \
                mock.patch.object(sb, 'account_agent', return_value=sb.AGENT_CODEX), \
                mock.patch.object(sb, 'codex_program', return_value=dict(pid=123, tty=True)), \
                mock.patch.object(sb, 'machine_name', return_value='test'):
            sb.codex_hook(dict(hook_event_name='SessionStart', session_id=new, source='compact'), 25,
                          env={'SB_INTERNAL': '1'}, ping=lambda _: None)
            self.assertEqual(sb._jget(path)['hook_at'], 20)
            for at, expected in [(10, 'busy'), (23, 'busy'), (30, 'stopped')]:
                sb.codex_hook(dict(hook_event_name='SessionStart', session_id=old), at,
                              env={'SB_INTERNAL': '1'}, ping=lambda _: None)
                self.assertEqual(sb._jget(path)['status'], expected)
