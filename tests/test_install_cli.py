"""Installer failures in a disposable home, with no services or network."""
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

INSTALL = Path(__file__).resolve().parents[1] / 'scripts' / 'install'


@unittest.skipUnless(os.name == 'posix', 'Unix installers')
class InstallCLI(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.home = Path(tmp.name)
        self.bin = self.home / '.local/bin'
        self.bin.mkdir(parents=True)
        self.helper = self.home / '.claude/switchboard/sb.py'
        self.helper.parent.mkdir(parents=True)
        self.helper.write_text('print("old helper ran")\n')
        self.env = dict(HOME=str(self.home), PATH=str(self.bin) + ':' + os.environ['PATH'],
                        TMPDIR=str(self.home), SWITCHBOARD_HUB_URL='http://127.0.0.1:1',
                        SWITCHBOARD_NODE_CONTROL='127.0.0.1:1')
        self.shim('uname', 'echo Linux')
        self.shim('systemctl', 'exit 1')

    def shim(self, name, script):
        path = self.bin / name
        path.write_text('#!/bin/sh\n' + script + '\n')
        path.chmod(0o755)

    def invoke(self, command, *args):
        return subprocess.run(['bash', str(INSTALL / command), *args], env=self.env, timeout=15,
                              stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)

    def test_failed_update_does_not_run_old_helper(self):
        source = self.home / 'new.py'
        source.write_text('print("new helper")\n')
        self.shim('cp', 'case "$2" in */sb.py.new*) exit 1 ;; esac\nexec /bin/cp "$@"')
        result = self.invoke('install-agent.sh', '--update', '--sb', str(source))
        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertIn('Could not copy the helper', result.stdout)
        self.assertNotIn('old helper ran', result.stdout)
        self.assertEqual(list(self.helper.parent.iterdir()), [self.helper])

    def test_failed_node_copy_cannot_report_linked(self):
        self.shim('switchboard-hub', 'exit 1')
        self.shim('install', 'exit 1')
        cfg = self.home / '.config/switchboard/node.json'
        cfg.parent.mkdir(parents=True)
        cfg.write_text('{}')
        node = self.home / '.local/share/switchboard/downloads/node/switchboard-node-linux'
        node.parent.mkdir(parents=True)
        node.write_text('#!/bin/sh\nexit 1\n')
        result = self.invoke('switchboard', 'link')
        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertIn('Could not install switchboard-node', result.stdout)
        self.assertFalse(list(self.home.glob('*/switchboard-node')))
        self.shim('cp', 'exit 1')
        result = self.invoke('switchboard', 'link')
        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertIn('Could not prepare switchboard-node', result.stdout)

    def test_service_failure_survives_status_display(self):
        service = self.home / '.config/systemd/user/switchboard.service'
        service.parent.mkdir(parents=True)
        service.touch()
        self.shim('systemctl', '[ "$2" != restart ]')
        self.shim('sleep', 'exit 0')
        self.shim('python3', 'echo "not answering"')
        for verb in ('start', 'restart'):
            result = self.invoke('switchboard', verb)
            self.assertNotEqual(result.returncode, 0, result.stdout)
            self.assertIn('could not start switchboard', result.stdout)
            self.assertIn('not answering', result.stdout)

    def test_undo_checks_the_loaded_service_path(self):
        for osname, file, tool in (
            ('Linux', '.config/systemd/user/switchboard.service', 'systemctl'),
            ('Darwin', 'Library/LaunchAgents/com.switchboard.server.plist', 'launchctl'),
        ):
            self.shim('uname', 'echo ' + osname)
            path = self.home / file
            path.parent.mkdir(parents=True)
            path.touch()
            for expected, loaded in ((1, 'elsewhere'), (0, str(path))):
                self.shim(tool, f'''
case "$*" in
  *show-environment*) exit 0 ;;
  *FragmentPath*) echo "{loaded}" ;;
  print*) echo " path = {loaded}" ;;
  *) touch "$HOME/stopped" ;;
esac''')
                result = self.invoke('switchboard', 'stop-setup')
                self.assertEqual(result.returncode, expected, result.stdout)
                self.assertEqual((self.home / 'stopped').exists(), not expected)
                (self.home / 'stopped').unlink(missing_ok=True)
            path.unlink()

    def test_undo_checks_all_units_before_stopping_and_resumes_after_first_move(self):
        units = self.home / '.config/systemd/user'
        wants = units / 'default.target.wants'
        wants.mkdir(parents=True)
        server = units / 'switchboard.service'
        other = units / 'switchboard-downloads.service'
        server.touch()
        other.touch()
        link = wants / other.name
        link.symlink_to(server)
        self.shim('systemctl', """
case "$*" in
  *show-environment*) exit 0 ;;
  *FragmentPath*) echo "$HOME/.config/systemd/user/$6" ;;
  *stop*) echo "$3" >> "$HOME/stopped" ;;
esac""")
        result = self.invoke('switchboard', 'stop-setup', 'systemd')
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse((self.home / 'stopped').exists())
        server.rename(units / 'switchboard.service.setup-backup')
        link.unlink()
        result = self.invoke('switchboard', 'stop-setup', 'systemd')
        self.assertEqual(result.returncode, 0, result.stdout)
        self.assertEqual((self.home / 'stopped').read_text().strip(), other.name)

    def test_retry_after_second_launch_agent_fails_skips_the_one_already_stopped(self):
        self.shim('uname', 'echo Darwin')
        agents = self.home / 'Library/LaunchAgents'
        agents.mkdir(parents=True)
        for part in ('server', 'hub', 'downloads'):
            (agents / f'com.switchboard.{part}.plist').touch()
        self.shim('launchctl', """
label=${2##*/}
case "$1" in
  print)
    [ ! -f "$HOME/$label.stopped" ] || exit 113
    echo " path = $HOME/Library/LaunchAgents/$label.plist" ;;
  bootout)
    if [ "$label" = com.switchboard.hub ] && [ ! -f "$HOME/retry" ]; then exit 1; fi
    echo "$label" >> "$HOME/stopped"
    touch "$HOME/$label.stopped" ;;
esac""")
        self.assertNotEqual(self.invoke('switchboard', 'stop-setup', 'launchd').returncode, 0)
        log = self.home / 'stopped'
        self.assertEqual(log.read_text().splitlines(), ['com.switchboard.server'])
        (self.home / 'retry').touch()
        for _ in range(2):
            result = self.invoke('switchboard', 'stop-setup', 'launchd')
            self.assertEqual(result.returncode, 0, result.stdout)
        self.assertEqual(log.read_text().splitlines(),
                         ['com.switchboard.server', 'com.switchboard.hub', 'com.switchboard.downloads'])
        self.assertEqual(self.helper.read_text(), 'print("old helper ran")\n')

    def test_undo_cannot_stop_a_reused_plain_pid(self):
        run = self.home / '.local/share/switchboard/run'
        run.mkdir(parents=True)
        (run / 'server.pid').write_text('12345')
        shell = self.home / 'shell'
        shell.write_text('kill() { [ "$1" = -0 ] || touch "$HOME/stopped"; }\n')
        self.env['BASH_ENV'] = str(shell)
        self.shim('ps', 'echo "python -u /other/server/server.py"')
        self.shim('sleep', 'exit 0')
        result = self.invoke('switchboard', 'stop-setup')
        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertFalse((self.home / 'stopped').exists())
        self.assertTrue((run / 'server.pid').exists())
