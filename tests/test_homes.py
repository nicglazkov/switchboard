import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
sys.path[:0] = [str(ROOT / 'server'), str(ROOT / 'agent')]
import fleet
import sb


class Homes(unittest.TestCase):
    def test_stay_awake_opt_in(self):
        f = fleet.Fleet([dict(name='desk', label='Desk', target='node:desk')])
        f.own_machine = lambda: 'desk'
        def poll():
            return f._list_req(f.config()[0]).get('keep_awake')
        self.assertFalse(poll())
        f.set_awake('desk', True)
        self.assertTrue(poll())
        f.own_machine = lambda: 'other'
        self.assertFalse(poll())
        with self.assertRaises(fleet.FleetError):
            f.set_awake('desk', 'false')
        f.state['desk']['sessions'] = [{'sid': 'a', 'status': 'busy'}]
        self.assertTrue(poll())
        f.set_awake('desk', False)
        self.assertFalse(poll())

    def test_power_unknown_does_not_inhibit(self):
        with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ, HOME=tmp, PATH=tmp), \
                patch.object(sb, 'IS_WIN', False), patch.object(sb.sys, 'platform', 'darwin'), \
                patch.object(sb.subprocess, 'check_output', side_effect=OSError):
            self.assertFalse(sb.external_power())

    def test_linux_power_checks_other_supplies_and_falls_back_to_upower(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(sb, 'IS_WIN', False), \
                patch.object(sb.sys, 'platform', 'linux'), patch.object(sb.subprocess, 'check_output') as upower:
            ac = Path(tmp)
            (ac / 'type').write_text('Mains')
            (ac / 'online').write_text('1')
            with patch.object(Path, 'iterdir', return_value=iter([ac / 'gone', ac])):
                self.assertTrue(sb.external_power())
            upower.assert_not_called()
            with patch.object(Path, 'iterdir', side_effect=FileNotFoundError):
                for report, powered in [('on-battery: no', True), ('on-battery: yes', False), ('', False)]:
                    upower.return_value = report
                    self.assertEqual(sb.external_power(), powered)

    def test_inhibitor_that_exits_does_not_report_held(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(sb, 'IS_WIN', False), \
                patch.object(sb, 'paths', return_value={'state': Path(tmp)}), \
                patch.object(sb, '_jdict', side_effect=[{'until': 80}, {}]), \
                patch.object(sb.time, 'time', return_value=10), patch.object(sb.time, 'sleep'), \
                patch.object(sb, 'external_power', return_value=True), patch.object(sb.subprocess, 'Popen') as launch:
            launch.return_value.poll.return_value = 1
            sb.awake_worker()
            self.assertEqual(json.loads((Path(tmp) / 'awake_status.json').read_text())['state'], 'unavailable')

    def test_unplugging_releases_linux_inhibitor(self):
        with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ, HOME=tmp, PATH=tmp), \
                patch.object(sb, 'IS_WIN', False), patch.object(sb.sys, 'platform', 'linux'), \
                patch.object(sb, 'paths', return_value={'state': Path(tmp)}), \
                patch.object(sb, '_jdict', side_effect=[{'until': 80}, {'until': 80}, {}]), \
                patch.object(sb.time, 'time', return_value=10), patch.object(sb.time, 'sleep'), \
                patch.object(sb, 'external_power', side_effect=[True, False]), \
                patch.object(sb.subprocess, 'Popen') as launch:
            launch.return_value.poll.return_value = None
            sb.awake_worker()
            launch.assert_called_once()
            self.assertEqual(launch.call_args.args[0][0], 'systemd-inhibit')
            launch.return_value.stdin.close.assert_called_once()
            launch.return_value.terminate.assert_called_once()

    def test_awake_worker_reports_unavailable_when_inhibitor_missing_and_held_when_started(self):
        with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ, HOME=tmp, PATH=tmp), \
                patch.object(sb, 'IS_WIN', False), patch.object(sb.sys, 'platform', 'linux'), \
                patch.object(sb, 'paths', return_value={'state': Path(tmp)}), \
                patch.object(sb, '_jdict', side_effect=[{'until': 80}, {}]), \
                patch.object(sb.time, 'time', return_value=10), patch.object(sb.time, 'sleep'), \
                patch.object(sb, 'external_power', return_value=True), \
                patch.object(sb.subprocess, 'Popen', side_effect=FileNotFoundError('no systemd-inhibit')):
            sb.awake_worker()
            status = json.loads((Path(tmp) / 'awake_status.json').read_text(encoding='utf-8'))
            self.assertEqual(status['state'], 'unavailable')

        with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ, HOME=tmp, PATH=tmp), \
                patch.object(sb, 'paths', return_value={'state': Path(tmp)}):
            (Path(tmp) / 'awake_status.json').write_text(json.dumps({'state': 'held', 'at': 100.0}), encoding='utf-8')
            self.assertEqual(sb.awake_status(now=150.0), {'state': 'held', 'at': 100.0})
            self.assertIsNone(sb.awake_status(now=300.0))

    def test_disabled_scope_skips_the_extra_interpreter(self):
        argv = ['claude', 'agents']
        with patch.object(sb.sys, 'platform', 'linux'), patch.object(os, 'getuid', return_value=501, create=True), \
                patch.object(Path, 'exists', return_value=True), patch.dict(os.environ, SWITCHBOARD_NO_SCOPE='1'):
            self.assertEqual(sb.scoped_launch('claude', argv), argv)
            del os.environ['SWITCHBOARD_NO_SCOPE']
            launch = sb.scoped_launch('claude', argv)
            self.assertEqual(launch[1:4], ['-I', '-c', sb.FAST_BOOT])
            self.assertEqual(launch[5:], ['scope-exec', 'claude'] + argv)

    def test_scope_attaches_only_self_and_failure_is_quiet(self):
        with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ, HOME=tmp, PATH=tmp), \
                patch.object(sb.sys, 'platform', 'linux'), patch.object(os, 'getuid', return_value=501, create=True):
            calls = []
            def fake(argv, **options):
                calls.append(argv)
                raise OSError()
            for kind in ('tmux', 'codex', 'keeper', 'claude'):
                self.assertFalse(sb.chat_scope(kind, fake))
                self.assertIn('StartTransientUnit', calls[-1])
                self.assertEqual(calls[-1][-5:], ['PIDs', 'au', '1', str(os.getpid()), '0'])
            self.assertEqual(len(calls), 4)

    @unittest.skipIf(os.name == 'nt', 'exec keeps the process only where it can')
    def test_the_step_before_a_start_runs_the_whole_command(self):
        def go(*argv):
            r = subprocess.run([sys.executable, str(ROOT / 'agent/sb.py'), 'scope-exec', *argv], capture_output=True, encoding='utf-8',
                               timeout=30, env=dict(os.environ, SWITCHBOARD_NO_SCOPE='1', PYTHONDONTWRITEBYTECODE='1'))
            return r.returncode, r.stdout.strip()
        show = 'import sys; print(sys.argv[1:]); sys.exit(3)'
        self.assertEqual(go('claude', sys.executable, '-c', show, 'agents', '--json'), (3, "['agents', '--json']"))
        self.assertEqual(go('tmux', '/bin/echo'), (0, ''))
        self.assertEqual(go('claude', '/nowhere/claude', 'agents'), (127, ''), 'a program that is not there is no success')

    def test_a_list_gets_a_scope_only_while_no_service_runs(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(sb, 'claude_dir', return_value=Path(tmp)):
            self.assertFalse(sb.service_runs('default'))
            (Path(tmp) / 'daemon').mkdir()
            f = Path(tmp) / 'daemon/roster.json'
            for pid, runs in ((os.getpid(), True), (None, False), (0, False), (True, False), (2 ** 40, False)):
                f.write_text(json.dumps({'supervisorPid': pid}), encoding='utf-8')
                self.assertIs(sb.service_runs('default'), runs, pid)

    def test_scope_success_does_not_run_a_second_command(self):
        from unittest.mock import Mock
        with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ, HOME=tmp, PATH=tmp), \
                patch.object(sb.sys, 'platform', 'linux'), patch.object(os, 'getuid', return_value=501, create=True):
            launcher = Mock()
            launcher.return_value.returncode = 0
            self.assertTrue(sb.chat_scope('keeper', launcher))
            launcher.assert_called_once()

    def test_deb_owns_menu_and_program(self):
        files = [ROOT / 'native/scripts/linux-deb.sh', ROOT / 'native/packaging/linux/switchboard.desktop']
        if not all(path.is_file() for path in files):
            self.skipTest('Linux packaging files are absent from this export')
        script, entry = (path.read_text(encoding='utf-8') for path in files)
        for check in ('dpkg-deb -x', 'libglib2.0-bin', 'libsecret-tools', 'amd64/X86-64', 'arm64/AArch64'):
            self.assertIn(check, script)
        for path in ('bin/switchboard-app', 'share/applications/switchboard.desktop',
                     'share/icons/hicolor/512x512/apps/switchboard.png', 'lib/switchboard/Switchboard'):
            self.assertIn('$root/usr/' + path, script)
        self.assertIn('Exec=switchboard-app', entry)
        self.assertIn('Icon=switchboard', entry)
        self.assertIn('arm64) arch=arm64', script)
        self.assertNotIn('$HOME', script)

    def test_windows_controls_require_standard_install(self):
        import winhome
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp) / 'Switchboard'
            here = base / 'app/server'
            here.mkdir(parents=True)
            env = {'LOCALAPPDATA': tmp}
            self.assertIsNone(winhome.installed(here, env))
            (base / 'switchboard.ps1').touch()
            self.assertEqual(winhome.installed(here, env), base)
            self.assertIsNone(winhome.installed(here, dict(env, SWITCHBOARD_BASE=tmp)))
            (base / 'by-hand.txt').touch()
            self.assertIsNone(winhome.installed(here, env))

    def test_slow_task_check(self):
        import winhome
        for answer in (True, False, None):
            with patch.object(winhome, '_probe', None), patch.object(winhome, '_known', None), \
                    patch.object(winhome, 'login', return_value=answer), \
                    patch.object(winhome.threading, 'Thread') as thread:
                self.assertEqual(winhome.login_status(), (None, True))
                self.assertEqual(winhome.login_status(), (None, True))
                thread.assert_called_once()
                thread.call_args.kwargs['target']()
                self.assertEqual(winhome.login_status(), (answer, False))
                # The next check keeps the last good answer on show.
                with patch.object(winhome.time, 'monotonic', return_value=float('inf')):
                    self.assertEqual(winhome.login_status(), (answer, answer is None))

    def test_windows_info_blocks_pending_and_mismatched_tasks(self):
        import serverctl
        from contextlib import ExitStack
        with ExitStack() as stack:
            for name, answer in dict(mode='windows', version=('0.9.58', ''), version_note='', why_not=None,
                                     update_state=None, hub={}, downloads={}, disk={}).items():
                stack.enter_context(patch.object(serverctl, name, return_value=answer))
            status = stack.enter_context(patch.object(serverctl.winhome, 'login_status'))
            for value, pending, allowed in [(None, True, False), (None, False, False), (False, False, True)]:
                status.return_value = (value, pending)
                info = serverctl.info(None)
                self.assertIs(info['can_manage'], allowed)
                self.assertEqual(info['why_not'] == 'Checking the sign-in tasks...', pending)

    def test_login_read_failure_is_unknown(self):
        import winhome
        with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ, HOME=tmp, PATH=tmp, SystemRoot=tmp), \
                patch.object(winhome.subprocess, 'run') as launch:
            launch.return_value.returncode = 1
            self.assertIsNone(winhome.login())
            self.assertEqual(launch.call_args.kwargs["timeout"], 30)
            launch.return_value.returncode = 0
            launch.return_value.stdout = 'off\n'
            self.assertIs(winhome.login(False), False)
            self.assertEqual(launch.call_args.kwargs['env']['SB_LOGIN_CHANGE'], 'off')

    def test_windows_update_preserves_sign_in_and_link(self):
        import selfupdate
        from unittest.mock import Mock
        with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ, HOME=tmp, PATH=tmp, SystemRoot=tmp), \
                patch.object(selfupdate.subprocess, 'Popen') as launch:
            with self.assertRaises(RuntimeError):
                selfupdate.windows_install(Path(tmp), False, True, Mock(), Mock())
            launch.assert_not_called()
            launch.return_value.stdout = ['== Running it\n']
            launch.return_value.wait.return_value = 0
            state = Mock()
            self.assertEqual(selfupdate.windows_install(Path(tmp), True, True, state, Mock())[0], 0)
            argv = launch.call_args.args[0]
            for flag in ('-NoLogon', '-KeepPython', '-NoSetup', '-NoLink', '-NoHub'):
                self.assertIn(flag, argv)
            self.assertNotIn('-Logon', argv)
            self.assertNotIn('-NoTasks', argv)
            self.assertEqual(selfupdate.windows_install(Path(tmp), True, False, state, Mock())[0], 0)
            argv_on = launch.call_args.args[0]
            launch.return_value.wait.return_value = 9
            for line, known in [('the new server did not start', True), ('unknown', False)]:
                launch.return_value.stdout = ['install-server: ' + line + ' private-detail']
                code, tail = selfupdate.windows_install(Path(tmp), True, False, state, Mock())
                self.assertEqual((code, bool(tail)), (9, known))
                self.assertNotIn('private-detail', str(tail))
            self.assertIn('-Logon', argv_on)
            self.assertNotIn('-NoLogon', argv_on)
