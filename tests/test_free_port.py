"""The ports tests give to servers they start later (helpers.free_port)."""
import re, socket, subprocess, sys, unittest
from pathlib import Path
from tests import helpers
from tests.helpers import free_port

ROOT = Path(__file__).resolve().parents[1]


class FreePortTest(unittest.TestCase):
    def test_nobody_else_is_given_it_before_the_server_is_up(self):
        port = free_port()
        self.assertTrue(1024 < port < 32768, 'the system gives higher ones to any connection')
        # another test file asks for one at the same time
        ask = ('import sys; from tests import helpers\n'
               'class Only:\n    def sample(self, *a): return [int(p) for p in sys.argv[1:]]\n'
               'helpers.random.SystemRandom = Only\n'
               'try: print(helpers.free_port())\nexcept OSError as e: print(e)')
        r = subprocess.run([sys.executable, '-c', ask, str(port)], cwd=ROOT, capture_output=True, text=True)
        self.assertEqual(r.stdout.strip(), 'no free port', r.stderr)
        with socket.socket() as busy:  # a port a program already listens on is passed over, and the next one is tried
            busy.bind(('127.0.0.1', 0))
            busy.listen()
            after = free_port()
            helpers._held.pop().close()
            r = subprocess.run([sys.executable, '-c', ask, str(port), str(busy.getsockname()[1]), str(after)], cwd=ROOT, capture_output=True, text=True)
            self.assertEqual(r.stdout.strip(), str(after), r.stderr)
        with socket.socket() as s:  # and the server itself can have it
            s.bind(('127.0.0.1', port))

    def test_the_rust_tests_take_theirs_from_elsewhere(self):
        rust = (ROOT / 'native/crates/sb-node/src/keys_tests.rs').read_text(encoding='utf-8')
        first, blocks, size = (int(re.search(rf'const {n}: u32 = ([\d_]+);', rust)[1]) for n in ('FIRST', 'BLOCKS', 'SIZE'))
        theirs = range(first, first + blocks * size)
        self.assertEqual([p for p in (free_port() for _ in range(30)) if p in theirs], [])


if __name__ == '__main__':
    unittest.main()
