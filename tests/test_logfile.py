"""The logs that are plain files (server/logfile.py): they stop at a size and keep a few old ones, while the part
that writes them runs on. Only a line written in the very moment a log is emptied may be lost."""
import os, subprocess, sys, threading, time, unittest
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'server'))
import logfile, server, serverctl  # noqa: E402


class Folder(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.d = Path(tmp.name)
        self.log = self.d / 'server.log'

    def names(self):
        return sorted(p.name for p in self.d.iterdir())

    def everything(self):
        return ''.join(p.read_text() for p in [*(logfile.old(self.log, n) for n in range(9, 0, -1)), self.log] if p.exists())


class SwitchTest(Folder):
    def test_boundary_and_failed_publish_with_full_history(self):
        self.log.write_bytes(b'old\nabc\ndef\n')
        logfile.switch(self.log, 4)
        self.assertEqual(logfile.old(self.log, 1).read_bytes(), b'abc\ndef\n')
        for n in (2, 3):
            logfile.old(self.log, n).write_text(str(n))
        self.log.write_text('live')
        before = {f.name: f.read_bytes() for f in self.d.iterdir()}
        real = os.replace

        def fail(a, b):
            if a == logfile.old(self.log, 'new'):
                raise OSError('busy')
            real(a, b)

        with mock.patch.object(logfile.os, 'replace', fail), self.assertRaises(OSError):
            logfile.switch(self.log, 4)
        self.assertEqual({f.name: f.read_bytes() for f in self.d.iterdir()}, before)


    def test_a_log_past_the_limit_is_emptied_and_three_old_ones_stay(self):
        for i in range(6):
            self.log.write_text(f'run {i}\n' * 10)
            logfile.trim(self.d, 50)
        self.assertEqual(self.names(), ['server.log', 'server.log.1', 'server.log.2', 'server.log.3'])
        self.assertEqual(self.log.read_text(), '')
        self.assertEqual([logfile.old(self.log, n).read_text()[:5] for n in (1, 2, 3)], ['run 5', 'run 4', 'run 3'])
        self.log.write_text('short\n')
        logfile.trim(self.d, 50)
        self.assertEqual(self.log.read_text(), 'short\n')

    def test_of_a_log_that_grew_for_months_only_the_end_is_kept(self):
        self.log.write_text(''.join(f'line {i}\n' for i in range(10_000)))
        logfile.trim(self.d, 500)
        kept = logfile.old(self.log, 1).read_text().splitlines()
        self.assertEqual(kept[-1], 'line 9999')
        self.assertLessEqual(logfile.old(self.log, 1).stat().st_size, 1000)
        self.assertRegex(kept[0], r'^line \d+$')

    def test_a_disk_with_no_room_leaves_the_log_as_it_was(self):
        self.log.write_text('x\n' * 100)
        # Rotation now writes bounded chunks directly. Fail the actual output.
        def full(path, mode):
            f = open(path, mode)
            if mode == 'wb':
                f.write = mock.Mock(side_effect=OSError(28, 'No space left on device'))
                writes.append(f.write)
            return f
        writes = []
        with mock.patch.object(logfile, 'open', full, create=True):
            logfile.trim(self.d, 50)
        writes[0].assert_called_once()
        self.assertEqual((self.log.read_text(), self.names()), ('x\n' * 100, ['server.log']))

    @unittest.skipIf(os.name == 'nt', 'a file held open by another program is emptied in place on a Mac and Linux')
    def test_a_program_that_holds_its_log_open_goes_on_writing_to_it(self):
        # as launchd and the switchboard command do it: the log is opened for the program, for appending
        code = "import sys, time\nfor i in range(400):\n    print('line', i, flush=True); time.sleep(.002)"
        with open(self.log, 'ab') as out:
            p = subprocess.Popen([sys.executable, '-c', code], stdout=out)
        while p.poll() is None:
            logfile.trim(self.d, 700)
            time.sleep(0.05)
        logfile.trim(self.d, 700)
        self.assertLessEqual(self.log.stat().st_size, 700, 'it stays small')
        self.assertGreater(len(self.names()), 2, 'it was switched while the program ran')
        self.assertNotIn('\0', self.everything(), 'no hole where the old text was')
        parts = [[int(line.split()[1]) for line in p.read_text().splitlines()]
                 for p in [*(logfile.old(self.log, n) for n in range(logfile.KEEP, 0, -1)), self.log] if p.exists()]
        got = [i for part in parts for i in part]
        self.assertEqual(got, sorted(set(got)), 'no line twice, all in order')
        for part in parts:  # what's missing was written as a log was emptied: between two of them, never inside one
            self.assertEqual(part, list(range(part[0], part[-1] + 1)) if part else [])
        self.assertGreater(sum(map(bool, parts)), 1, 'it went on writing after the log was emptied')

    def test_busy_rotation_preserves_even_the_oldest_archive(self):
        for n in (1, 2, 3):
            logfile.old(self.log, n).write_bytes(str(n).encode())
        self.log.write_bytes(b'live')
        real = os.replace

        def grow(a, b):
            real(a, b)
            if a == logfile.old(self.log, 'new'):
                with self.log.open('ab') as f:
                    f.write(b'x' * 30)

        with mock.patch.object(logfile.os, 'replace', grow):
            logfile.switch(self.log, 4)
        self.assertEqual(self.everything(), '321live' + 'x' * 30)
        self.assertEqual(len(self.names()), 4)

    def test_busy_rotation_leaves_no_duplicate_archive(self):
        self.log.write_text('first\n' * 10)
        logfile.old(self.log, 1).write_text('older\n')
        real = os.replace

        def grow(a, b):
            real(a, b)
            if Path(a) == logfile.old(self.log, 'new') and Path(b) == logfile.old(self.log, 1):
                with self.log.open('a') as f:
                    f.write('late\n' * 50)  # more than four catch-up reads

        with mock.patch.object(logfile.os, 'replace', grow):
            logfile.trim(self.d, 50)
        self.assertEqual(self.log.read_text(), 'first\n' * 10 + 'late\n' * 50)
        self.assertEqual(self.everything(), 'older\n' + self.log.read_text())
        logfile.trim(self.d, 200)
        self.assertEqual(self.everything(), 'older\n' + 'first\n' * 10 + 'late\n' * 50)

    def test_what_is_written_until_the_log_is_emptied_is_kept(self):
        self.log.write_text('x\n' * 100)
        real = os.replace

        def replace(a, b):  # a line lands while the old logs move up
            real(a, b)
            with open(self.log, 'a') as f:
                f.write(f'late {Path(b).name}\n')
        logfile.old(self.log, 1).write_text('older\n')
        with mock.patch.object(logfile.os, 'replace', replace):
            logfile.trim(self.d, 50)
        self.assertEqual(logfile.old(self.log, 1).read_text().splitlines()[-2:], ['late server.log.2', 'late server.log.1'])
        self.assertEqual(self.log.read_text(), '')

    @unittest.skipIf(os.name == 'nt', 'fcntl')
    def test_only_the_servers_own_log_opened_for_appending_is_safe_to_empty(self):
        self.log.write_text('')
        for flags, other, want in ((os.O_APPEND, False, True), (0, False, False), (os.O_APPEND, True, False)):
            fd = os.open(self.d / 'other' if other else self.log, os.O_WRONLY | os.O_CREAT | flags)
            self.addCleanup(os.close, fd)
            self.assertIs(logfile.appends_to(self.log, fd), want, (flags, other))
        self.assertFalse(logfile.appends_to(self.d / 'nothing'))


class PipeTest(Folder):
    """How each part's output reaches its log on Windows."""

    def test_unterminated_output_cannot_grow_forever(self):
        with mock.patch.object(os, 'read', side_effect=[b'x' * 100] * 10 + [b'']):
            logfile.pipe(self.log, 0, 100)
        self.assertTrue(logfile.old(self.log, 1).exists())
        self.assertLessEqual(self.log.stat().st_size, 200)

    def test_the_output_of_a_running_program_is_split_between_lines(self):
        r, w = os.pipe()
        t = threading.Thread(target=logfile.pipe, args=(self.log, r, 300))
        t.start()
        for i in range(200):
            os.write(w, f'line {i}\n'.encode())
        os.close(w)
        t.join(20)
        os.close(r)
        got = self.everything().splitlines()
        self.assertEqual(got, [f'line {i}' for i in range(200 - len(got), 200)])
        self.assertEqual(self.names(), ['server.log', 'server.log.1', 'server.log.2', 'server.log.3'])
        for p in self.d.iterdir():
            self.assertLess(p.stat().st_size, 320)

    def test_it_runs_as_a_program_and_adds_to_the_log_that_is_there(self):
        self.log.write_text('before\n')
        subprocess.run([sys.executable, str(ROOT / 'server' / 'logfile.py'), str(self.log)], input=b'after\nno end', check=True)
        self.assertEqual(self.log.read_text(), 'before\nafter\nno end')

    def test_a_log_that_cannot_be_switched_goes_on_and_is_not_tried_at_every_line(self):
        r, w = os.pipe()
        os.write(w, b'a line\n' * 50)
        os.close(w)
        with mock.patch.object(logfile, 'switch', side_effect=PermissionError('in use')) as s:
            logfile.pipe(self.log, r, 100)
        os.close(r)
        self.assertEqual(s.call_count, 1)
        self.assertEqual(self.log.read_text(), 'a line\n' * 50)

    def ended(self, first, env=None, more=''):
        """A part that logs, whose writer is killed, and that goes on logging: its exit code and what it said."""
        code = (f'import sys; sys.path.insert(0, {str(ROOT / "server")!r})\n'
                'import logfile, server, traceback\n' + first +
                'server.log("one"); sys.stdin.readline()\n' + more +
                'for i in range(50): server.log(f"line {i}")\n'
                'print("to stderr", file=sys.stderr)\n'
                'open(sys.argv[1], "w").write("went on")\n')
        w = subprocess.Popen([sys.executable, str(ROOT / 'server' / 'logfile.py'), str(self.log)], stdin=subprocess.PIPE)
        p = subprocess.Popen([sys.executable, '-c', code, str(self.d / 'end')], stdin=subprocess.PIPE, stdout=w.stdin, stderr=w.stdin,
                             env=dict(os.environ, **(env or {})))
        w.stdin.close()
        try:
            end = time.monotonic() + 30
            while time.monotonic() < end:
                try:
                    if 'one' in self.log.read_text():
                        break
                except FileNotFoundError:
                    pass
                time.sleep(0.02)
            else:
                self.fail('The writer never logged the first line')
            w.kill()
            w.wait(10)
            p.communicate(b'go\n', timeout=20)
        finally:
            w.kill()
            w.wait(10)
            p.kill()
            p.wait(10)
        self.assertEqual((self.d / 'end').read_text() if (self.d / 'end').exists() else 'stopped', 'went on')
        return self.everything()

    def test_a_part_whose_writer_ended_writes_the_log_itself(self):
        said = self.ended('logfile.safe_output()\n', {logfile.PATH_KEY: str(self.log)})
        for line in ['one', 'has ended', 'line 0', 'line 49', 'to stderr']:
            self.assertEqual(said.count(line + '\n') if line != 'has ended' else said.count(line), 1, line)

    def test_and_keeps_its_size_down(self):
        self.ended('logfile.safe_output(); logfile.MAX_BYTES, logfile.EVERY = 300, 0\n', {logfile.PATH_KEY: str(self.log)})
        self.assertEqual(self.names(), ['end', 'server.log', 'server.log.1', 'server.log.2', 'server.log.3'])
        self.assertIn('line 49', self.everything())
        self.assertLess(self.log.stat().st_size, 400)

    def test_a_part_that_does_not_know_its_log_goes_on_too(self):
        self.assertNotIn('line 0', self.ended('logfile.safe_output()\n'))

    def test_every_part_starts_with_it(self):
        for part in ('server', 'downloads'):
            main = (ROOT / 'server' / f'{part}.py').read_text(encoding='utf-8').split("if __name__ == '__main__':")[1]
            self.assertTrue(main.strip().startswith('logfile.safe_output()'), part)

    def test_the_windows_installer_sends_every_part_through_it(self):
        ps1 = (ROOT / 'scripts' / 'install' / 'install-server.ps1').read_text(encoding='utf-8')
        self.assertIn(r'$set$cmdline 2>&1 | ""$pyw"" ""$App\server\logfile.py"" ""$log"""', ps1)
        self.assertNotIn('>> ""$log""', ps1)
        self.assertIn('set ""SWITCHBOARD_LOG=$log"" && $set$cmdline', ps1)


class ShownTest(Folder):
    def test_the_newest_lines_are_there_right_after_a_switch(self):
        self.log.write_text(''.join(f'line {i}\n' for i in range(100)))
        logfile.trim(self.d, 50)
        with mock.patch.object(serverctl, 'mode', return_value='plain'), mock.patch.object(serverctl, 'log_folder', return_value=self.d):
            self.assertEqual(serverctl.logs('server', 10).splitlines(), [f'line {i}' for i in range(90, 100)])
            with open(self.log, 'a') as f:
                f.write('new\n')
            self.assertEqual(serverctl.logs('server', 10).splitlines(), [f'line {i}' for i in range(91, 100)] + ['new'])

    def test_where_the_logs_are(self):
        self.assertEqual(serverctl.log_folder('launchd').parts[-3:], ('Library', 'Logs', 'Switchboard'))
        self.assertEqual(serverctl.log_folder('plain').parts[-2:], ('switchboard', 'logs'))
        self.assertIsNone(serverctl.log_folder('systemd'))
        self.assertIsNone(serverctl.log_folder('checkout'))
        with mock.patch.dict(os.environ, LOCALAPPDATA=str(self.d)):
            os.environ.pop('SWITCHBOARD_BASE', None)
            self.assertEqual(serverctl.log_folder('windows'), self.d / 'Switchboard' / 'logs')
        with mock.patch.dict(os.environ, SWITCHBOARD_BASE=str(self.d / 'b')):
            self.assertEqual(serverctl.log_folder('windows'), self.d / 'b' / 'logs')


class RepeatsTest(unittest.TestCase):
    def setUp(self):
        self.now, self.out = 0.0, []
        self.say = logfile.Repeats(self.out.append, clock=lambda: self.now)

    def test_a_message_that_repeats_is_written_once_with_a_count(self):
        for m in ('a', 'a', 'a', 'b', 'a'):
            self.say(m)
        self.assertEqual(self.out, ['a', '(the same again, 2 more times)', 'b', 'a'])

    def test_one_that_goes_on_says_so_once_a_minute(self):
        for _ in range(130):
            self.say('down')
            self.now += 1
        self.assertEqual(self.out, ['down'] + ['(the same again, 60 more times)'] * 2)

    def test_one_that_stopped_is_counted_without_another_message(self):
        self.say('a')
        self.say.tick()
        self.say('a')
        self.say.tick()
        self.assertEqual(self.out, ['a'])
        self.now = 61
        self.say.tick()
        self.say.tick()
        self.assertEqual(self.out, ['a', '(the same again, 1 more time)'])

    def test_the_servers_log_uses_it_once_it_runs(self):
        with mock.patch.object(server, 'REPEATS', self.say):
            server.log('x')
            server.log('x')
        self.assertEqual(self.out, ['x'])


if __name__ == '__main__':
    unittest.main()
