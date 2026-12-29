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

    def test_process_comparison_ignores_exited_and_vanished_programs(self):
        with tempfile.TemporaryDirectory() as root:
            proc = Path(root)
            for pid, state in [('1', 'S'), ('2', 'Z'), ('3', None)]:
                (proc / pid).mkdir()
                if state:
                    (proc / pid / 'stat').write_text(f'{pid} (a) name) {state} 1')
            self.assertEqual(lab.live_processes(proc), {'1'})

    def test_damage_detected_before_restore_or_uninstall(self):
        with tempfile.TemporaryDirectory() as root:
            home = Path(root)
            samples = lab.seed_chats(home)
            marker = home / '.config/switchboard/rehearsal.txt'
            marker.parent.mkdir(parents=True)
            marker.write_text('before')
            (home / '.claude/history.jsonl').unlink()
            for action in ('Update', 'Restore'):
                with self.assertRaisesRegex(ValueError, action + ' changed .claude/history.jsonl'):
                    lab.check_personal(home, samples, action)

    def test_changed_provider_files_fail_uninstall(self):
        with tempfile.TemporaryDirectory() as root:
            home = Path(root)
            samples = lab.seed_chats(home)
            for name, data in samples.items():
                (home / name).write_bytes(b'changed')
                with self.assertRaisesRegex(ValueError, name):
                    lab.check_uninstall(home, samples)
                (home / name).write_bytes(data)

    def test_uninstall_checks_programs_and_personal_files(self):
        with tempfile.TemporaryDirectory() as root:
            home = Path(root)
            samples = lab.seed_chats(home)
            marker = home / '.config/switchboard/rehearsal.txt'
            marker.parent.mkdir(parents=True)
            marker.write_text('before')
            app = home / '.local/share/switchboard/app'
            app.mkdir(parents=True)
            with self.assertRaisesRegex(ValueError, 'Still installed'):
                lab.check_uninstall(home, samples)
            app.rmdir()
            lab.check_uninstall(home, samples)
            marker.write_text('changed')
            with self.assertRaisesRegex(ValueError, 'personal'):
                lab.check_uninstall(home, samples)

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

    def test_updates_reject_partial_collect(self):
        import hashlib
        import subprocess
        import sys
        script = Path(__file__).resolve().parents[1] / 'scripts/agents/release/steps.py'
        if not script.is_file():
            self.skipTest('Private release scripts are absent from the export')
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            out = root / 'release'
            out.mkdir()
            templates = root / 'templates'
            templates.mkdir()
            for name in ('update-mac.sh', 'update-windows.ps1'):
                (templates / name).write_text('@SHA:sb.py@')
            digest = hashlib.sha256(b'old').hexdigest()
            (root / 'release.sha256').write_text(digest + '  sb.py\n')
            command = [sys.executable, str(script), 'updates', '1.2.3', str(out), str(templates), folder, 'unused']
            (out / 'sb.py').write_bytes(b'new')
            result = subprocess.run(command, capture_output=True, text=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn('sb.py changed since collect', result.stderr)
            (out / 'sb.py').write_bytes(b'old')
            subprocess.run(command, capture_output=True, check=True)
            self.assertEqual((root / 'update-windows.ps1').read_text(), digest)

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
        self.assertIn('for f in check symbols try rehearse updates;', (steps / 'publish.sh').read_text())

    def release_script(self, name='release.sh'):
        path = Path(__file__).resolve().parents[1] / 'scripts/agents/release' / name
        if not path.is_file():
            self.skipTest('Private release scripts are absent from the export')
        return path.read_text()

    def test_release_dependencies(self):
        script = self.release_script()
        plan = script.split('  all) checkout', 1)[1]
        sequence = ['parallel_steps linux mac-sign windows python', '"$V" kit', '"$V" collect',
                    'parallel_steps check rehearse symbols updates', '"$V" try', '"$V" give-back']
        for part in sequence:
            self.assertIn(part, plan)
            plan = plan.split(part, 1)[1]
        mac = script.split('  mac-sign)', 1)[1].split(';;', 1)[0]
        self.assertLess(mac.index('"$V" mac'), mac.index('"$V" sign'))
        self.assertNotIn('build-mac.sh', script)
        self.assertIn('parallel_steps try-linux try-mac try-windows\n  passed try', script)

    def test_failed_parallel_step_drains_siblings_and_stops(self):
        import shutil
        import subprocess
        if not shutil.which('bash'):
            self.skipTest('Bash required')
        function = self.release_script().split('parallel_steps() {', 1)[1].split('\n}', 1)[0]
        with tempfile.TemporaryDirectory() as directory:
            folder = Path(directory)
            (folder / 'fake.sh').write_text('echo "$2"\n[ "$2" != linux ]\n')
            result = subprocess.run(['bash', '-c', '''
set -eu
DRY=0 V=1.2.3 LOGS="$1" ME="$1/fake.sh"
say() { :; }
stop() { echo "$*"; exit 1; }
parallel_steps() {''' + function + '''
}
parallel_steps linux windows
echo continued
''', 'release', directory], capture_output=True, text=True)
            self.assertEqual(result.returncode, 1, result.stderr)
            self.assertIn('failed: linux', result.stdout)
            self.assertNotIn('continued', result.stdout)
            self.assertEqual((folder / 'windows-step.log').read_text(), 'windows\n')

    def test_report_separates_old_offline_and_unverified(self):
        import contextlib
        import io
        import json
        from unittest.mock import patch
        source = self.release_script('on-server.sh').split("<<'PYTHON'", 1)[1].split("\n", 1)[1].split('\nPYTHON', 1)[0]
        rows = [{'version': '1.2.3'}, {'version': '1.2.2'}, {'nodes': [
            {'name': 'Work', 'online': True, 'version': '1.2.1'},
            {'name': 'Personal', 'online': False, 'version': '1.2.3'}]}]
        rows.append({'machines': [{'name': 'Desk', 'online': True, 'versions': {'agent': 'abcd123'}}]})
        out = io.StringIO()
        with tempfile.TemporaryDirectory() as folder, patch.dict('os.environ', {
            'SWITCHBOARD_CONFIG_DIR': folder, 'SWITCHBOARD_PORT': '', 'SWITCHBOARD_HUB_PORT': '8202'
        }), patch('sys.argv', ['-', '1.2.3', '123abcd']), contextlib.redirect_stdout(out):
            (Path(folder) / 'ports.json').write_text('{"server":8140,"hub":8142,"downloads":8131}')

            def report(data, status):
                results = [io.BytesIO(json.dumps(r).encode()) for r in data] if data else OSError
                with patch('urllib.request.urlopen', side_effect=results) as fetch, self.assertRaises(SystemExit) as rc:
                    exec(source, {})
                self.assertEqual(rc.exception.code, status)
                self.assertEqual([c.args[0] for c in fetch.call_args_list], [
                    'http://127.0.0.1:8140/api/server', 'http://127.0.0.1:8202/healthz',
                    'http://127.0.0.1:8202/internal/nodes', 'http://127.0.0.1:8140/api/machines'])

            report(rows, 1)
            report(None, 1)
            rows[1]['version'] = rows[2]['nodes'][0]['version'] = '1.2.3'
            rows[2]['nodes'][1]['online'] = True
            report(rows, 1)  # only the helper differs
            rows[3]['machines'][0]['versions']['agent'] = '123abcd'
            report(rows, 0)
        self.assertIn('Desk helper abcd123 expected 123abcd', out.getvalue())
        self.assertIn('exit "$status"', self.release_script('on-server.sh'))
        for line in ('server 1.2.3 OK', 'hub 1.2.2 expected 1.2.3', 'Work 1.2.1 expected 1.2.3',
                     'Personal OFFLINE', 'server not verified', 'Could not check linked computers.'):
            self.assertIn(line, out.getvalue())
