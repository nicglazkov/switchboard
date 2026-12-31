"""Exercise ConPTY and the private job on Windows with no installed agent or account."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import unittest
from multiprocessing.connection import Client

from unittest import mock

if not (Path(__file__).resolve().parents[1] / 'agent' / 'sb.py').is_file():
    raise unittest.SkipTest('Helper source is missing')
from tests.helpers import fresh_sb


class TerminalInput(unittest.TestCase):
    def test_partial_paste_finishes_or_stops_on_a_broken_pipe(self):
        with tempfile.TemporaryDirectory() as temp:
            sb = fresh_sb(Path(temp))
            data = 'a🌍b'.encode()
            with mock.patch.object(sb.os, 'write', side_effect=[2, 4, 0]) as write:
                sb._win_codex_input(7, data)
                write.assert_has_calls([mock.call(7, data), mock.call(7, data[2:])])
                with self.assertRaises(BrokenPipeError):
                    sb._win_codex_input(7, data)


class WindowsScreen(unittest.TestCase):
    """What the host tells the helper of the terminal (_WinCodexNow). The order of the parts is what ConPTY sent for the real Codex."""
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.sb = fresh_sb(Path(self.temp.name))
        self.now, line = self.sb._WinCodexNow(20, 8), '\u2500' * 20
        # a full row goes on in the next one without a line end
        self.put(f'\x1b[?25l\x1b[2J\x1b[4;1H\x1b[38;2;128;128;2m{line}\x1b[m\x1b[1m\u203a\x1b[22m \x1b[2mAsk\x1b[22m\x1b[K\r\n{line}  \x1b[1m?\x1b[22m keys\x1b[K'
                 '\x1b[5;3H\x1b[?25h')

    def put(self, text):
        self.now.put(text.encode())

    def look(self):
        d = json.loads(self.now.answer(b'L', None))
        return self.sb._CodexView(d['screen'], d['x'], d['y'], d['cursor'])

    def test_the_box_and_the_hint_in_it_are_read(self):
        view = self.look()
        self.assertEqual((view.box, view.at), ('', (2, 4)))
        self.put('mine\x1b[K')
        self.assertEqual(self.look().box, 'mine')
        self.put('\x1b[?25l')
        self.assertIsNone(self.look().box)

    def test_a_key_goes_in_only_where_the_cursor_was_seen(self):
        got = []
        at = lambda x, y: b'P' + bytes([x, 0, y, 0])  # noqa: E731
        self.assertEqual(self.now.answer(at(2, 4) + b'\r', got.append), b'1')
        self.assertEqual(self.now.answer(at(3, 4) + b'\r', got.append), b'0')
        self.put('\x1b[?25l')
        self.assertEqual(self.now.answer(at(2, 4) + b'\r', got.append), b'0')
        self.assertEqual(got, [b'\r'])

    def test_rows_scroll_inside_a_region_and_letters_split_between_reads(self):
        now = self.sb._WinCodexNow(10, 4)
        for part in (b'a\r\nb\r\nc\r\nd\x1b[1;', b'3r\x1b[3;1H\n\xe2\x80', b'\xa2\x1b[1;1H\x1bM'):
            now.put(part)
            now.answer(b'L', None)
        self.assertEqual(json.loads(now.answer(b'L', None))['screen'].split('\n'), ['', 'b', 'c', 'd'])


@unittest.skipUnless(sys.platform == 'win32', 'Windows pseudoconsole')
class WindowsTerminal(unittest.TestCase):
    def test_reopen_resize_and_stop_only_one_job(self):
        from tests.helpers import require_named_pipe, require_job
        require_named_pipe()
        require_job(codex=True)
        with tempfile.TemporaryDirectory() as temp:
            home = Path(temp)
            sb = fresh_sb(home)
            env = dict(os.environ, HOME=temp, USERPROFILE=temp, SB_USER_HOME=temp,
                       SWITCHBOARD_HUB_URL='http://127.0.0.1:1', SWITCHBOARD_NODE_CONTROL='http://127.0.0.1:1')
            child = home / 'stand in.py'
            child.write_text("""import os
print('READY', flush=True)
while True:
    text = input()
    print('SAW-' + text + '-' + str(os.get_terminal_size().columns), flush=True)
""")
            host = home / 'host.py'
            host.write_text("""import sys
sys.path.insert(0, sys.argv[1])
import sb
console = sb._win_codex_console
sb._win_codex_console = lambda argv: console([sys.executable, sys.argv[2]])
sys.exit(sb._win_codex_host(sys.argv[3]))
""")
            hosts = []

            def start():
                run = os.urandom(10).hex()
                sb._jput(sb._codex_run_path(run), dict(run=run, created=time.time()))
                proc = subprocess.Popen([sys.executable, str(host), str(Path(sb.__file__).parent), str(child), run],
                                        env=env, stdin=subprocess.DEVNULL, creationflags=0x208)
                hosts.append(proc)
                for _ in range(200):
                    rec = sb.codex_run_get(run)
                    if rec and rec.get('win_ready'):
                        return rec
                    self.assertIsNone(proc.poll())
                    time.sleep(0.05)
                self.fail('terminal did not start')

            def open_view(rec):
                return Client(sb._win_codex_pipe(rec['run']), family='AF_PIPE', authkey=bytes.fromhex(rec['win_pipe']))

            def see(view, text):
                data = b''
                until = time.monotonic() + 5
                while time.monotonic() < until:
                    if view.poll(0.1):
                        data += view.recv_bytes()
                        if text in data:
                            return
                self.fail('expected terminal output was missing')

            try:
                first, other = start(), start()
                with open_view(first) as view:
                    see(view, b'READY')
                    view.send_bytes(b'R' + bytes([96, 0, 30, 0]))
                    view.send_bytes(b'Iwork\r')
                    see(view, b'SAW-work-96')
                # Another helper process can find the run from disk.
                sb = fresh_sb(home)
                with open_view(sb.codex_run_get(first['run'])) as view:
                    see(view, b'SAW-work-96')
                    view.send_bytes(b'R' + bytes([82, 0, 25, 0]))
                    view.send_bytes(b'Iagain\r')
                    see(view, b'SAW-again-82')
                self.assertTrue(sb.codex_stop_run(first['run']))
                hosts[0].wait(timeout=5)
                self.assertEqual(sb.codex_alive(), {other['run']})
                with open_view(other) as view:
                    see(view, b'READY')
                self.assertTrue(sb.codex_stop_run(other['run']))
            finally:
                for host_process in hosts:
                    if host_process.poll() is None:
                        host_process.kill()
                    host_process.wait(timeout=5)
