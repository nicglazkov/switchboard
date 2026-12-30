"""The acceptance runner must not promote a partial fixture to device evidence."""
from collections import Counter
from contextlib import redirect_stdout
import importlib.util
import io
import os
from pathlib import Path
import re
import sys
from types import SimpleNamespace
import unittest
from unittest.mock import patch

HERE = Path(__file__).resolve().parents[1] / 'scripts/checks/tries'
if not (HERE / "run.py").is_file():
    raise unittest.SkipTest("The acceptance runner is absent from the public export")


def module(name):
    spec = importlib.util.spec_from_file_location(name, HERE / (name + '.py'))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


class Acceptance(unittest.TestCase):
    def setUp(self):
        with patch.object(sys, 'path', list(sys.path)), patch.dict(sys.modules, {'run': module('run')}):
            self.runner = module('criteria')

    def test_one_line_per_requirement_including_missing_hosts(self):
        expected = {337: 5, 558: 3, 594: 3, 618: 1, 348: 4, 349: 4, 351: 4, 464: 4,
                    1002: 1, 645: 5, 342: 4, 321: 3}
        r = self.runner
        for system in ('linux', 'mac', 'windows'):
            out = io.StringIO()
            with patch.object(r, 'SYSTEM', system), patch.object(r, 'WIN', system == 'windows'), \
                    patch.dict(os.environ, {'SB_TRY_CPU': '1', 'SB_TRY_NODE': 'node.exe'}), \
                    patch.object(r, 'scope', return_value=('PASS', 'scope')), \
                    patch.object(r.run, 'python_checks', return_value=('PASS', 'python')), \
                    patch.object(r.run, 'rust_checks', return_value=('PASS', 'rust')) as rust, redirect_stdout(out):
                self.assertEqual(r.main(), 1)
            lines = out.getvalue().splitlines()
            self.assertTrue(all(re.fullmatch(r'(PASS|SKIP) #\d+\.\d+ .+', line) for line in lines))
            self.assertEqual(Counter(int(line.split('#')[1].split('.')[0]) for line in lines), expected)
            self.assertEqual(len({line.split()[1] for line in lines}), len(lines))
            self.assertIn('SKIP #645.5', out.getvalue())
            self.assertIn('SKIP #342.4', out.getvalue())
            self.assertIn(('PASS' if system == 'windows' else 'SKIP') + ' #594.3', out.getvalue())
            self.assertTrue(all(call.kwargs['progress'] is False for call in rust.call_args_list))

    def test_partial_finding_never_hides_failure(self):
        r = self.runner
        result = r.combine(('SKIP', 'unsupported'), ('FAIL', 'bad exit'))
        self.assertEqual(r.partial(result, 'device needed'), result)
        with patch.object(r, 'checks', return_value=[(337, result)]), redirect_stdout(io.StringIO()):
            self.assertEqual(r.main(), 2)

    def test_child_has_private_home_and_cannot_inherit_live_settings(self):
        run = self.runner.run
        with patch.dict(os.environ, {'SB_HOME': 'outside', 'SWITCHBOARD_HUB_URL': 'outside',
                                     'CODEX_HOME': 'outside'}), patch.object(run.subprocess, 'run') as launch:
            run.child([sys.executable, '-V'])
        args = launch.call_args.kwargs
        env = args['env']
        self.assertFalse(Path(args['cwd']).exists())
        for key in ('HOME', 'USERPROFILE', 'LOCALAPPDATA', 'APPDATA', 'SB_TRIES_HOME', 'TMPDIR'):
            self.assertEqual(env[key], args['cwd'])
        for key in ('SWITCHBOARD_HUB_URL', 'SWITCHBOARD_URL', 'SWITCHBOARD_NODE_CONTROL'):
            self.assertEqual(env[key], 'http://127.0.0.1:1')
        self.assertNotIn('CODEX_HOME', env)
        self.assertNotIn('SB_HOME', env)
        self.assertEqual(args['creationflags'], run.FLAGS)

    def test_only_aggregate_measurements_are_printed(self):
        run = self.runner.run
        proc = SimpleNamespace(returncode=0, stdout='unrelated output\nMEASURE awake 10 20\nMEASURE asleep 5 12\nTRY_OK\n')
        names = ['tests.try_linux.Twenty.test_idle_batch']
        with patch.object(run, 'child', return_value=proc):
            status, detail = run.python_checks(names, 'board', 1)
            self.assertEqual(status, 'PASS')
            self.assertIn('asleep RSS 5 bytes CPU 12 ns', detail)
            self.assertNotIn('unrelated', detail)
            proc.stdout = 'TRY_OK\n'
            self.assertEqual(run.python_checks(names, 'board', 1)[0], 'FAIL')
