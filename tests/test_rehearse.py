import importlib.util
from pathlib import Path
import tempfile
import unittest

spec = importlib.util.spec_from_file_location('rehearse', Path(__file__).resolve().parents[1] / 'scripts/lab/rehearse.py')
lab = importlib.util.module_from_spec(spec)
spec.loader.exec_module(lab)


class Rehearsal(unittest.TestCase):
    def test_offline_without_host_mounts(self):
        with self.assertRaises(ValueError):
            lab.container('--privileged')
        command = lab.container('fixture')
        self.assertIn('--network=none', command)
        self.assertIn('--pull=never', command)
        self.assertIn('--read-only', command)
        self.assertFalse(set(command) & {'--mount', '-v', '--privileged'})

    def test_reports_each_wrong_part(self):
        with self.assertRaisesRegex(ValueError, 'hub, helper, node'):
            lab.check_versions('2', dict(server='2', hub='1'))

    def test_uninstall_checks_programs_and_personal_files(self):
        with tempfile.TemporaryDirectory() as root:
            home = Path(root)
            marker = home / '.config/switchboard/rehearsal.txt'
            marker.parent.mkdir(parents=True)
            marker.write_text('before')
            app = home / '.local/share/switchboard/app'
            app.mkdir(parents=True)
            with self.assertRaisesRegex(ValueError, 'Still installed'):
                lab.check_uninstall(home)
            app.rmdir()
            lab.check_uninstall(home)
            marker.write_text('changed')
            with self.assertRaisesRegex(ValueError, 'personal'):
                lab.check_uninstall(home)

    def test_restore_keeps_both_copies(self):
        with tempfile.TemporaryDirectory() as root:
            saved, home = Path(root) / 'saved', Path(root) / 'home'
            home.mkdir()
            (home / 'data').write_bytes(b'new')
            (saved / 'home').mkdir(parents=True)
            (saved / 'home/data').write_bytes(b'old')
            with self.assertRaises(ValueError):
                lab.restore(home, saved)
            (saved / 'ready').touch()
            lab.restore(home, saved)
            self.assertEqual((home / 'data').read_bytes(), b'old')
            self.assertEqual((home.parent / 'after-update/data').read_bytes(), b'new')

    def test_live_writer_reopens_the_restored_path_for_each_previous_version(self):
        import subprocess
        import sys
        writer = """
import os, sys
from pathlib import Path
for line in sys.stdin:
    with (Path(sys.argv[1]) / 'history').open('a') as f:
        f.write(line)
    print(os.getpid(), flush=True)
"""
        for version in ('1.0.9', '1.0.10'):
            with self.subTest(version=version), tempfile.TemporaryDirectory() as root:
                saved, home = Path(root) / 'saved', Path(root) / 'home'
                home.mkdir()
                (saved / 'home').mkdir(parents=True)
                (saved / 'home/history').write_text(version + '\n')
                (saved / 'ready').touch()
                with subprocess.Popen([sys.executable, '-I', '-B', '-c', writer, str(home)],
                                      stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True) as child:
                    try:
                        pid = None
                        for action in ('updated', 'restored'):
                            if action == 'restored':
                                lab.restore(home, saved)
                            child.stdin.write(action + '\n')
                            child.stdin.flush()
                            current = int(child.stdout.readline())
                            if pid is None:
                                pid = current
                            self.assertEqual(current, pid)
                    finally:
                        child.stdin.close()
                        child.wait(timeout=10)
                self.assertEqual(child.returncode, 0)
                self.assertEqual((home / 'history').read_text(), version + '\nrestored\n')
                self.assertEqual((home.parent / 'after-update/history').read_text(), 'updated\n')

    def test_by_hand_uses_two_newest_versions_and_refuses_changed_bytes(self):
        import hashlib
        import io
        import tarfile
        with tempfile.TemporaryDirectory() as root:
            folders = []
            for version in ('1.0.1', '1.0.9', '1.0.10', '1.0.11'):
                folder = Path(root) / version
                folders.append(folder)
                kit = folder / 'release/switchboard-server-kit.tar.gz'
                kit.parent.mkdir(parents=True)
                with tarfile.open(kit, 'w:gz') as archive:
                    info = tarfile.TarInfo('kit/VERSION')
                    data = (version + ' (abcdef)\n').encode()
                    info.size = len(data)
                    archive.addfile(info, io.BytesIO(data))
                digest = hashlib.sha256(kit.read_bytes()).hexdigest()
                (folder / 'release.sha256').write_text(digest + '  ' + kit.name + '\n')
            kits = lab.by_hand(folders[-1])
            self.assertEqual([f.parent.parent for f in kits], folders[1:])
            kits[1].write_bytes(b'changed')
            with self.assertRaisesRegex(ValueError, '1.0.10'):
                lab.by_hand(folders[-1])

    def test_restarted_or_replayed_chat_fails(self):
        from unittest.mock import Mock, patch
        chat = Mock(pid=123)
        chat.poll.return_value = None
        with patch.object(lab.select, 'select', return_value=([chat.stdout], [], [])):
            chat.stdout.readline.return_value = '["a",123,1,"update"]'
            lab.ask({'a': chat}, 1, 'update')
            with self.assertRaisesRegex(ValueError, 'restore'):
                lab.ask({'a': chat}, 2, 'restore')
            chat.poll.return_value = 0
            with self.assertRaisesRegex(ValueError, 'exited'):
                lab.ask({'a': chat}, 2, 'restore')

    def test_rebuilt_files_need_a_fresh_rehearsal_before_publication(self):
        import subprocess
        import sys
        root = Path(__file__).resolve().parents[1]
        script = root / 'scripts/agents/release/steps.py'
        if not script.is_file():
            self.skipTest('Private release scripts are absent from the export')
        with tempfile.TemporaryDirectory() as folder:
            sums = Path(folder) / 'release.sha256'
            sums.write_text('0' * 64 + '  sb.py\n')
            helper = Path(folder) / 'agent/sb.py'
            helper.parent.mkdir()
            helper.write_text('changed')
            result = subprocess.run([sys.executable, str(script), 'same', folder, '1.2.3', str(sums)],
                                    capture_output=True, text=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('sb.py', result.stderr)
        self.assertIn('Run collect, check, rehearse, symbols, try and updates again', result.stderr)
        guide = (root / 'docs/release-by-hand.md').read_text(encoding='utf-8')
        self.assertIn('run `collect`, `check`, `rehearse`, `symbols`, `try` and `updates` again before publishing', guide)

    def test_rollback_clears_alerts_before_the_server_changes(self):
        guide = Path(__file__).resolve().parents[1] / 'docs/release-by-hand.md'
        if not guide.is_file():
            self.skipTest('Private release guide is absent from the export')
        steps = guide.read_text(encoding='utf-8').split('## Going back', 1)[1]
        self.assertLess(steps.index('Clear outstanding alerts'), steps.index('3. The home server.'))
        self.assertIn('check Notification Center for stale notifications', steps)
        self.assertIn('After going back, refresh again', steps)

    def test_by_hand_publication_requires_the_rehearsal_stamp(self):
        steps = Path(__file__).resolve().parents[1] / 'scripts/agents/release'
        if not steps.is_dir():
            self.skipTest('Private release scripts are absent from the export')
        release = (steps / 'release.sh').read_text()
        self.assertIn('check rehearse symbols', release)
        self.assertIn('passed rehearse', release)
        self.assertIn('for f in check symbols try rehearse;', (steps / 'publish.sh').read_text())
