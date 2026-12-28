"""Offline tests for the release proof. These never invoke Docker."""
import argparse
import os
import importlib.util
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

SCRIPT = Path(__file__).resolve().parents[1] / 'scripts/checks/linux-lifecycle.py'
if not SCRIPT.is_file():
    raise unittest.SkipTest('Release proof not included in this export')
spec = importlib.util.spec_from_file_location('linux_lifecycle', SCRIPT)
proof = importlib.util.module_from_spec(spec)
spec.loader.exec_module(proof)


class Evidence(unittest.TestCase):
    def test_hash_mode_and_removal(self):
        with tempfile.TemporaryDirectory() as folder:
            f = Path(folder) / 'file'
            f.write_bytes(b'one')
            f.chmod(0o600)
            first = proof.record(f)
            f.write_bytes(b'two')
            second = proof.record(f)
            # The read-only bit also changes the reported mode on Windows.
            f.chmod(0o400 if os.name == 'nt' else 0o700)
            try:
                third = proof.record(f)
            finally:
                f.chmod(0o600)
            self.assertNotEqual(first['sha256'], second['sha256'])
            self.assertNotEqual(second['mode'], third['mode'])
            a = {'files': {'content': first, 'mode': second, 'missing': first}}
            b = {'files': {'content': second, 'mode': third, 'extra': third}}
            self.assertFalse(proof.diff(a, a))
            found = proof.diff(a, b)
            self.assertEqual([(r['path'], r['change']) for r in found],
                             [('content', 'changed'), ('extra', 'added'), ('missing', 'removed'), ('mode', 'changed')])
            self.assertFalse(any(r['reason'] for r in found))

    def test_shared_directory_never_excuses_its_contents_or_a_link(self):
        path = str(proof.HOME / '.local/bin')
        rows = proof.diff({}, {'files': {path: {'kind': 'd'}, path + '/switchboard': {'kind': '-'}}})
        self.assertTrue(rows[0]['reason'])
        self.assertIsNone(rows[1]['reason'])
        self.assertIsNone(proof.allowed('files', path, 'added', {'kind': 'l'}))
        self.assertIsNone(proof.allowed('files', path, 'changed', {'kind': 'd'}))
        self.assertIsNone(proof.allowed('files', path, 'removed', None))
        for section in ('ports', 'units', 'profiles', 'processes', 'cron'):
            self.assertIsNone(proof.diff({}, {section: {path: 'new'}})[0]['reason'])

    def test_only_an_existing_journal_may_change(self):
        journal = '/run/journal/' + 'a' * 32 + '/system.journal'
        self.assertTrue(proof.allowed('files', journal, 'changed', {'kind': '-'}))
        self.assertIsNone(proof.allowed('files', journal, 'added', {'kind': '-'}))
        self.assertIsNone(proof.allowed('files', journal + '.old', 'changed', {'kind': '-'}))

    def test_fallback_and_failed_exec_clean_up_only_created_ids(self):
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            (root / 'switchboard-server-kit.tar.gz').touch()
            args = argparse.Namespace(image='debian:12', old=root, new=root, privileged=False, plain=False)
            ids = iter(['a' * 64, 'b' * 64])
            calls = []

            def fake(*cmd, **kw):
                calls.append(cmd)
                if cmd[0] == 'create':
                    self.assertIn('--network=none', cmd)
                    self.assertIn('--pull=never', cmd)
                    self.assertNotIn('--privileged', cmd)
                    self.assertEqual(len([a for a in cmd if a.endswith(',readonly')]), 2)
                    return next(ids)
                if cmd[0] == 'exec' and ('-i' in cmd or cmd[1] == 'a' * 64):
                    raise RuntimeError('no session or script failure')
                return ''

            with patch.object(proof, 'docker', fake), self.assertRaises(RuntimeError):
                proof.drive(args, {})
            self.assertEqual([c for c in calls if c[0] == 'rm'],
                             [('rm', '-f', '-v', x * 64) for x in 'ab'])
