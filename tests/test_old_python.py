"""The helper and the installers run on whatever Python a computer has. A Mac comes with 3.9, which refuses some f-strings
that newer versions take, and then nothing in the file runs."""
import ast
import re
import subprocess
import sys
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
QUOTE = re.compile(r"""^[a-zA-Z]*('{3}|"{3}|'|")""")


def new_only(source):
    """The lines with f-strings that Python before 3.12 can't read: a backslash, a # or the string's own quote inside {}."""
    lines, bad = [x.encode() for x in source.split('\n')], []

    def text(n):
        part = lines[n.lineno - 1:n.end_lineno]
        part[-1] = part[-1][:n.end_col_offset]
        part[0] = part[0][n.col_offset:]
        return b'\n'.join(part).decode()
    for n in ast.walk(ast.parse(source)):
        if isinstance(n, ast.JoinedStr):
            whole = text(n)
            quote = QUOTE.match(whole)
            # (a string in several pieces can have a quote for each, so only one in one piece is looked at for that)
            one = quote and not re.search(r"""['"]\s*\n\s*[a-zA-Z]*['"]""", whole)
            for v in n.values:
                if isinstance(v, ast.FormattedValue):
                    inside = text(v.value)
                    if '\\' in inside or '#' in inside or one and quote[1] in inside:
                        bad.append(v.lineno)
    return bad


class OldPythonTest(unittest.TestCase):
    @unittest.skipIf(sys.version_info < (3, 12), 'this Python refuses them by itself')
    def test_the_check_finds_them(self):
        for s in (r'''f"{a or 'it\'s'}"''', '''f'{a['b']}' ''', '''f"{a or '#'}"'''):
            self.assertEqual(new_only(s), [1], s)
        for s in (r'''f"{a['b']} it's\n"''', """f'''{a['b']}'''""", '''f"{a!r:>{n}}"'''):
            self.assertEqual(new_only(s), [], s)

    def test_every_program_can_be_read_by_python_3_9(self):
        for top in ('agent', 'server', 'scripts/install'):  # (what runs on a person's computer)
            for p in sorted((ROOT / top).rglob('*.py')):
                with self.subTest(str(p.relative_to(ROOT))):
                    source = p.read_text(encoding='utf-8')
                    ast.parse(source, feature_version=(3, 9))
                    if sys.version_info >= (3, 12):  # (an older one refused it already, and says a wrong place for what is inside {})
                        self.assertEqual(new_only(source), [])

    @unittest.skipUnless(Path('/usr/bin/xcode-select').exists(), "only a Mac has Apple's Python")
    def test_apples_python_reads_the_helper(self):
        if subprocess.run(['/usr/bin/xcode-select', '-p'], capture_output=True).returncode:
            self.skipTest("Apple's tools aren't installed")
        r = subprocess.run(['/usr/bin/python3', '-c', 'import sys; compile(open(sys.argv[1], encoding="utf-8").read(), "sb.py", "exec")',
                            str(ROOT / 'agent/sb.py')], capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stderr)


if __name__ == '__main__':
    unittest.main()
