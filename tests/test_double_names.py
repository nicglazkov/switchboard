"""No module defines a top-level name twice. When two branches each add a function of the same name in different
places, git merges them without a conflict and Python keeps the last one."""
import ast, unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def doubles(source):
    """[(name, first line, later line)] for the functions, classes and values set directly in the module. What is
    inside an if/else or a try is left out: that is one name for each system."""
    seen, out = {}, []
    for n in ast.parse(source).body:
        if isinstance(n, (ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef)):
            names = [n.name]
        elif isinstance(n, (ast.Assign, ast.AnnAssign)):
            targets = n.targets if isinstance(n, ast.Assign) else [n.target]
            names = [x.id for t in targets for x in ast.walk(t) if isinstance(x, ast.Name) and isinstance(x.ctx, ast.Store)]
        else:
            continue
        for name in names:
            if name in seen:
                out.append((name, seen[name], n.lineno))
            seen[name] = n.lineno
    return out


class DoubleNamesTest(unittest.TestCase):
    def test_no_module_defines_a_name_twice(self):
        files = [ROOT / 'agent' / 'sb.py', *sorted((ROOT / 'server').glob('**/*.py'))]
        self.assertGreater(len(files), 5)
        for f in files:
            with self.subTest(f.relative_to(ROOT).as_posix()):
                self.assertEqual(doubles(f.read_text(encoding='utf-8')), [], 'the later one replaces the earlier: rename one')

    def test_what_counts(self):
        self.assertEqual(doubles('def a(): pass\nB = 1\ndef a(x): pass\nclass B: pass\n'), [('a', 1, 3), ('B', 2, 4)])
        self.assertEqual(doubles('if X:\n    def a(): pass\nelse:\n    def a(): pass\n'
                                 'try:\n    B = 1\nexcept OSError:\n    B = 2\n'), [])


if __name__ == '__main__':
    unittest.main()
