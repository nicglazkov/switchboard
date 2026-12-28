"""The public repository runs these tests too, with fewer files: each test file has to load there, or skip itself."""
import fnmatch
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
PATHS = ROOT / 'scripts/public/paths.txt'
LOAD = '''
import importlib, pathlib, traceback, unittest
bad = 0
for f in sorted(pathlib.Path('tests').glob('test_*.py')):
    try:
        importlib.import_module('tests.' + f.stem)
    except unittest.SkipTest:
        pass
    except BaseException:
        bad += 1
        print(f.name, traceback.format_exc())
raise SystemExit(bool(bad))
'''


class PublicRunner(unittest.TestCase):
    def test_only_an_uncaught_module_skip_counts(self):
        import runpy
        skip = runpy.run_path(str(ROOT / 'scripts/test-python.py'))['skipped_on_load']
        trace = 'Traceback (most recent call last):\n  File "test.py", line 1\n'
        self.assertTrue(skip(1, trace + 'unittest.case.SkipTest: private source absent\r\n'))
        self.assertTrue(skip(1, trace + 'unittest.case.SkipTest\n'))
        self.assertFalse(skip(1, trace + 'unittest.case.SkipTestError: failed\n'))
        self.assertFalse(skip(1, trace + 'ImportError: missing dependency\n'))
        self.assertFalse(skip(1, 'Ran 1 test\n' + trace + 'unittest.case.SkipTest\n'))
        self.assertFalse(skip(124, trace + 'unittest.case.SkipTest\n'))


@unittest.skipUnless(PATHS.exists(), 'this is the public copy')
class PublicTests(unittest.TestCase):
    def test_every_test_file_loads_in_the_public_copy(self):
        lines = [x.strip() for x in PATHS.read_text(encoding='utf-8').splitlines() if x.strip() and not x.startswith('#')]
        keep, drop = [x for x in lines if x[0] != '!'], [x[1:] for x in lines if x[0] == '!']

        def among(path, rules):
            return any((r.endswith('/') and path.startswith(r)) or fnmatch.fnmatchcase(path, r) for r in rules)
        with tempfile.TemporaryDirectory() as tmp:
            for top in ('agent', 'docs', 'native/scripts', 'scripts', 'server', 'tests'):
                for folder, dirs, files in os.walk(ROOT / top):
                    dirs[:] = [d for d in dirs if d != '__pycache__']
                    for name in files:
                        src = Path(folder, name)
                        path = src.relative_to(ROOT).as_posix()
                        if among(path, keep) and not among(path, drop):
                            (Path(tmp) / path).parent.mkdir(parents=True, exist_ok=True)
                            shutil.copy(src, Path(tmp) / path)
            self.assertFalse((Path(tmp) / 'tests/test_ios_transfer_views.py').exists())
            shutil.copy(ROOT / 'branding.toml', tmp)
            env = dict(os.environ, PYTHONPATH=tmp, PYTHONDONTWRITEBYTECODE='1', HOME=tmp,
                       SWITCHBOARD_HUB_URL='http://127.0.0.1:1', SWITCHBOARD_NODE_CONTROL='127.0.0.1:1')
            r = subprocess.run([sys.executable, '-c', LOAD], cwd=tmp, env=env, stdin=subprocess.DEVNULL,
                               stdout=subprocess.PIPE, stderr=subprocess.STDOUT, universal_newlines=True, timeout=300)
            self.assertEqual(r.returncode, 0, r.stdout[-6000:])


if __name__ == '__main__':
    unittest.main()
