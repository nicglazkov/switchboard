"""The private trial manifest must not quietly lose a case or report a partial pass."""
import ast
import os
from pathlib import Path
import runpy
import unittest
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / 'scripts/checks/tries/paths.py'


@unittest.skipUnless(SCRIPT.is_file(), 'Private checks are absent from this export')
class PathTrials(unittest.TestCase):
    def test_each_group_names_concrete_cases(self):
        groups = runpy.run_path(str(SCRIPT))['groups']()
        self.assertTrue({'move', 'switch', 'sleep', 'waiting', 'link', 'setup', 'purge', 'scale', 'port'} <= groups.keys())
        # One case can prove something for several issues, but counts once in each.
        for group, names in groups.items():
            self.assertEqual(len(names), len(set(names)), group)
        cases = sorted({name for names in groups.values() for name in names})
        trees = {}
        for name in cases:
            with self.subTest(name=name):
                package, module, cls, method = name.split('.')
                self.assertEqual(package, 'tests')
                if module not in trees:
                    trees[module] = ast.parse((ROOT / package / (module + '.py')).read_text(encoding='utf-8'))
                klass, = [n for n in trees[module].body if isinstance(n, ast.ClassDef) and n.name == cls]
                self.assertIn(method, [n.name for n in klass.body if isinstance(n, ast.FunctionDef)])

    def test_supervisor_never_starts_in_an_unprepared_home(self):
        supervise = runpy.run_path(str(SCRIPT))['supervise']
        with mock.patch.dict(os.environ, {}, clear=True), mock.patch('subprocess.run') as start:
            self.assertNotEqual(supervise('alerts', [], []), 0)
            start.assert_not_called()

    def test_missing_result_skip_and_timeout_are_failures(self):
        import subprocess
        import tempfile
        functions = runpy.run_path(str(SCRIPT))
        dead = functions['DEAD']
        here = str(Path.cwd())
        env = dict(HOME=here, SB_TRIES_HOME=here, SWITCHBOARD_HUB_URL=dead, SWITCHBOARD_NODE_CONTROL=dead, SWITCHBOARD_URL=dead)
        with tempfile.TemporaryDirectory() as d, mock.patch.dict(os.environ, env), \
                mock.patch('tests.temproot.use', return_value=d), mock.patch('tests.temproot.cannot', return_value=''):
            for msg, code in [('', 0), ('TRY_SKIP tests.case', 2), ('TRY_OK', 1), ('TRY_OK', 0)]:
                def finish(cmd, **kwargs):
                    kwargs['stdout'].write(msg + '\n')
                    return subprocess.CompletedProcess(cmd, code)
                with mock.patch('subprocess.run', side_effect=finish):
                    result = functions['supervise']('alerts', ['tests.case'], [])
                    self.assertEqual(result == 0, msg == 'TRY_OK' and code == 0)
            with mock.patch('subprocess.run', side_effect=subprocess.TimeoutExpired('worker', 54)):
                self.assertNotEqual(functions['supervise']('alerts', ['tests.case'], []), 0)
