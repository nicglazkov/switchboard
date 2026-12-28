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
