"""scripts/public: the leak check looks at names, says what it skipped, and the export copies a commit."""
import os, shutil, stat, subprocess, sys, unittest
from pathlib import Path
from tempfile import mkdtemp

PUBLIC = Path(__file__).resolve().parents[1] / 'scripts' / 'public'


def remove(top):
    """Git's own files are read-only, and Windows removes no read-only file."""
    for d, _, names in os.walk(top) if os.name == 'nt' else ():
        for n in names:
            os.chmod(os.path.join(d, n), stat.S_IWRITE)
    shutil.rmtree(top)


class Base(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(mkdtemp()).resolve()
        self.addCleanup(remove, self.tmp)
        self.repo = self.tmp / 'repo'
        self.repo.mkdir()
        self.deny = self.tmp / 'deny.txt'
        self.deny.write_text('zanzibar\n')

    def write(self, name, data='fine\n', root=None):
        p = (root or self.repo) / name
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_bytes(data if isinstance(data, bytes) else data.encode())

    def git(self, *args, root=None):
        env = {k: v for k, v in os.environ.items() if not k.startswith('GIT_')}
        return subprocess.run(['git', '-c', 'user.name=T', '-c', 'user.email=t@example.com', '-c', 'commit.gpgsign=false',
                               *args], cwd=root or self.repo, env=env, check=True, capture_output=True, text=True).stdout

    def commit(self, root=None):
        self.git('add', '-A', '-f', root=root)
        self.git('commit', '-q', '-m', 'change', root=root)

    def scan(self, *args):
        r = subprocess.run([sys.executable, str(PUBLIC / 'leakscan.py'), '--deny', str(self.deny), *args,
                            str(self.repo)], capture_output=True, text=True)
        return r.returncode, r.stdout + r.stderr


class ScanTest(Base):
    def test_a_file_name_and_a_folder_name(self):
        self.write('docs/zanzibar.md')
        code, out = self.scan()
        self.assertEqual(code, 1, out)
        (self.repo / 'docs/zanzibar.md').unlink()
        self.write('zanzibar/a.md')
        self.assertEqual(self.scan()[0], 1)

    def test_an_address_in_a_name(self):
        self.write('notes-someone@personal-domain.net.txt')  # leakscan: allow
        self.assertEqual(self.scan()[0], 1)

    def test_a_link_to_a_private_place(self):
        from tests.helpers import fixture_symlink
        fixture_symlink(self.tmp / 'zanzibar', self.repo / 'x')
        self.assertEqual(self.scan()[0], 1)

    def test_a_skipped_folder_is_listed_and_checked_with_strict(self):
        self.write('build/a.txt', 'zanzibar\n')
        code, out = self.scan()
        self.assertEqual(code, 0, out)
        self.assertIn('not checked: build/', out)
        self.assertIn('1 not checked', out)
        code, out = self.scan('--strict')
        self.assertEqual(code, 1)
        self.assertIn('private term', out)

    def test_a_big_file_is_listed_and_stops_a_strict_run(self):
        self.write('big.bin', b'x' * (21 * 1024 * 1024))
        code, out = self.scan()
        self.assertEqual(code, 0)
        self.assertIn('not checked: big.bin: 21 MB', out)
        self.assertEqual(self.scan('--strict')[0], 1)

    def test_old_names_and_old_big_files_in_history(self):
        self.git('init', '-q')
        self.write('same.txt', 'the same\n')
        self.write('zanzibar.txt', 'the same\n')  # one blob with two names
        self.commit()
        (self.repo / 'zanzibar.txt').unlink()
        self.commit()
        self.assertEqual(self.scan()[0], 0)
        code, out = self.scan('--history')
        self.assertEqual(code, 1)
        self.assertIn('history zanzibar.txt: name', out)
        self.deny.write_text('# none\n')
        self.write('big.bin', b'y' * (21 * 1024 * 1024))
        self.commit()
        (self.repo / 'big.bin').unlink()
        self.commit()
        code, out = self.scan('--history')
        self.assertEqual(code, 0, out)
        self.assertIn('big.bin: 21 MB', out)
        self.assertEqual(self.scan('--history', '--strict')[0], 1)

    def test_a_clean_folder_is_clean(self):
        self.write('docs/home/index.md')  # leakscan: allow
        self.write('a.txt')
        self.assertEqual(self.scan('--strict'), (0, 'leakscan: clean\n'))


class HistoryCacheTest(Base):
    def setUp(self):
        super().setUp()
        import importlib.util
        spec = importlib.util.spec_from_file_location('scanner', PUBLIC / 'leakscan.py')
        self.scanner = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(self.scanner)
        self.cache = self.tmp / 'private/history.json'
        self.git('init', '-q')
        self.write('a.txt', 'firstsample')
        self.commit()
        self.assertEqual(self.history(), (['firstsample'], []))

    def history(self):
        from unittest.mock import patch
        scanner = self.scanner
        deny = scanner.load_deny(self.deny)
        found, skipped = [], []
        with patch.object(scanner, 'check_text', wraps=scanner.check_text) as check:
            scanner.scan_history(self.repo, deny, found, skipped, self.cache, scanner.history_rules(deny, set(), self.deny))
        self.assertFalse(skipped)
        return [c.args[1] for c in check.call_args_list if c.args[0].startswith('history ')], found

    def test_warm_history_only_reads_new_content(self):
        self.assertEqual(self.history(), ([], []))
        self.write('b.txt', 'secondsample')
        self.commit()
        self.assertEqual(self.history(), (['secondsample'], []))
        self.assertNotIn('firstsample', self.cache.read_text())

    def test_changed_rule_rechecks_old_blob(self):
        import re
        self.scanner.RULES.append(('test rule', re.compile('firstsample')))
        self.assertTrue(self.history()[1])
        self.assertTrue(self.history()[1])  # a hit is never cached as clean

    def test_changed_list_rechecks_old_blob(self):
        self.deny.write_text('firstsample')
        self.assertTrue(self.history()[1])

    def test_damaged_cache_rechecks_everything(self):
        import json
        data = json.loads(self.cache.read_text())
        data['clean'].append('extra')
        for bad in (json.dumps(data), '{'):
            self.cache.write_text(bad)
            self.assertEqual(self.history(), (['firstsample'], []))

    def test_rewritten_history_rechecks_commit_even_with_same_tree(self):
        self.git('commit', '--amend', '-qm', 'zanzibar')
        texts, found = self.history()
        self.assertFalse(texts)
        self.assertTrue(any('message' in line for line in found))

    def test_a_new_history_hit_cannot_hide_behind_a_clean_checkout(self):
        self.write('b.txt', 'zanzibar')
        self.commit()
        (self.repo / 'b.txt').unlink()
        self.commit()
        self.assertTrue(self.history()[1])


@unittest.skipUnless((PUBLIC / 'export.py').exists(), 'the public copy has no export.py')
class ExportTest(Base):
    def setUp(self):
        super().setUp()
        for f in ('export.py', 'leakscan.py'):
            self.write(f'scripts/public/{f}', (PUBLIC / f).read_bytes())
        self.write('scripts/public/paths.txt', 'docs/\nbranding.toml\nscripts/public/leakscan.py\n!docs/private.md\n')
        self.write('branding.toml')
        self.write('docs/a.md', 'committed\n')
        self.write('docs/private.md')
        self.git('init', '-q')
        self.commit()
        self.dest = self.tmp / 'public'
        self.dest.mkdir()
        self.git('init', '-q', root=self.dest)

    def export(self, *args, to=None):
        r = subprocess.run([sys.executable, str(self.repo / 'scripts/public/export.py'), '--to', str(to or self.dest),
                            '--deny', str(self.deny), '-m', 'Release', *args], capture_output=True, text=True,
                           env=dict(os.environ, HOME=str(self.tmp), PYTHONDONTWRITEBYTECODE='1'))
        return r.returncode, r.stdout + r.stderr

    def export_ok(self):
        code, out = self.export()
        if code and 'PermissionError:' in out and ('in write_file' in out or 'in mkdtemp' in out):
            from tests.helpers import require_child_temp
            require_child_temp(dict(os.environ, PYTHONDONTWRITEBYTECODE='1'))
        self.assertEqual(code, 0, out)
        return out

    def test_batch_preserves_blob_boundaries(self):
        samples = {'b.dat': b'abc\0def\n\n', 'c.md': b'', 'd.md': b'no newline'}
        for name, data in samples.items():
            self.write('docs/' + name, data)
        self.commit()
        self.export_ok()
        for name, data in samples.items():
            self.assertEqual((self.dest / 'docs' / name).read_bytes(), data)

    def test_it_copies_the_commit_and_says_which(self):
        self.write('docs/a.md', 'half finished\n')
        out = self.export_ok()
        self.assertIn('copying commit ' + self.git('rev-parse', '--short', 'HEAD').strip(), out)
        self.assertIn('left out', out)
        self.assertEqual((self.dest / 'docs/a.md').read_text(), 'committed\n')
        self.assertFalse((self.dest / 'docs/private.md').exists())

    def test_files_git_ignores_there_stay_and_old_ones_go(self):
        self.write('docs/.gitignore', 'mine.txt\n')
        self.write('docs/old.md')
        self.commit()
        self.export_ok()
        self.write('docs/mine.txt', 'keep', root=self.dest)
        self.git('rm', '-q', 'docs/old.md')
        self.commit()
        self.export_ok()
        self.assertFalse((self.dest / 'docs/old.md').exists())
        self.assertTrue((self.dest / 'docs/mine.txt').exists())

    def test_it_only_fills_a_copy_of_the_public_repository(self):
        self.write('app.py', root=self.dest)
        self.commit(root=self.dest)
        code, out = self.export()
        self.assertNotEqual(code, 0)
        self.assertTrue((self.dest / 'app.py').exists())
        self.assertNotEqual(self.export(to=self.repo)[0], 0, 'nor this one')
        self.assertTrue((self.repo / 'docs/private.md').exists())

    def test_a_name_a_build_folder_and_a_big_file_stop_it(self):
        for name, data in (('docs/zanzibar.md', 'x'), ('docs/build/x.md', 'zanzibar'), ('docs/big', b'x' * (21 * 1024 * 1024))):
            with self.subTest(name=name):
                self.write(name, data)
                self.commit()
                self.assertNotEqual(self.export()[0], 0)
                self.assertFalse((self.dest / 'docs').exists())
                self.git('rm', '-q', '-f', name)
                self.commit()

    def test_unsaved_rules_stop_it(self):
        self.write('scripts/public/paths.txt', 'docs/\n!docs/a.md\n')
        self.assertNotEqual(self.export()[0], 0)


if __name__ == '__main__':
    unittest.main()
