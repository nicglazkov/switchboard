"""Git runs only for changes, pull requests and explicit master job operations.
Reads use a private Git directory. Master jobs also need guarded access to real refs and worktrees."""
import ast, re, unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
IS_GIT = re.compile(r'(?i)(?:.*[/\\\\])?git(?:\.exe)?(?:\s.*)?', re.S)


def starts(source):
    """[line] where the word git is handed to a call or opens a command. The words of an error are no command."""
    tree, out = ast.parse(source), []
    errors = {n.exc for n in ast.walk(tree) if isinstance(n, ast.Raise)}

    def walk(n):
        args = []
        if isinstance(n, ast.Call) and n not in errors and not (isinstance(n.func, ast.Attribute) and n.func.attr in ('get', 'startswith', 'endswith', 'setdefault', 'pop')):
            args = n.args
        elif isinstance(n, ast.List):
            args = n.elts[:1]
        for a in args:
            if isinstance(a, ast.JoinedStr) and a.values:
                a = a.values[0]
            if isinstance(a, ast.Constant) and isinstance(a.value, str) and IS_GIT.fullmatch(a.value):
                out.append(a.lineno)
        for c in ast.iter_child_nodes(n):
            walk(c)
    walk(tree)
    return out


def users(tree, name):
    """The functions (Class.method for one in a class) that use a name, as a variable or an attribute."""
    out = set()

    def walk(n, at):
        if isinstance(n, (ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef)):
            at = at if at and isinstance(at[-1], ast.FunctionDef) else (*at, n)  # one inside a function counts as that one
        if (isinstance(n, ast.Name) and n.id == name) or (isinstance(n, ast.Attribute) and n.attr == name):
            out.add('.'.join(x.name for x in at))
        for c in ast.iter_child_nodes(n):
            walk(c, at)
    walk(tree, ())
    return out


class GitCalls(unittest.TestCase):
    def test_the_check_sees_a_git_call(self):
        for bad in ("run(['git', 'status'])", "which('git')", "os.system('git log')", "run(f'git -C {d} log')", "run([r'C:\\x\\git.exe'])", "argv = ['/usr/bin/git']",
                    "raise Odd(run('git log'))"):
            self.assertTrue(starts(bad), bad)
        for fine in ("x.get('git')", "row = {'git': True}", "print('no git here')", "a in ('ssh', 'git')", "raise Odd('Git can not read this.')"):
            self.assertFalse(starts(fine), fine)

    def test_git_is_never_started(self):
        found = []
        for folder in ('agent', 'server'):
            for p in sorted((ROOT / folder).rglob('*.py')):
                text = p.read_text(encoding='utf-8')
                allowed = range(0)
                if p == ROOT / 'agent' / 'sb.py':  # where git is, passed only to _Git (below)
                    at = next(n for n in ast.parse(text).body if isinstance(n, ast.FunctionDef) and n.name == '_git_exe')
                    allowed = range(at.lineno, at.end_lineno + 1)
                found += [f'{p.relative_to(ROOT)}:{n}' for n in starts(text) if n not in allowed]
        for p in sorted((ROOT / 'native' / 'crates').rglob('*.rs')):
            for i, ln in enumerate(p.read_text(encoding='utf-8').splitlines(), 1):
                if re.search(r'(?:Command::new|command|quiet)\(\s*"git(?:\.exe)?"', ln):
                    found.append(f'{p.relative_to(ROOT)}:{i}')
        self.assertEqual(found, [])

    @unittest.skipUnless((ROOT / 'agent' / 'sb.py').is_file(), 'Requires helper source')
    def test_only_changes_pull_requests_and_master_jobs_start_it(self):
        """The whole way from a request to git, so no other code can take a part of it. pull_request_again, which the server
        asks for by itself, isn't on it."""
        tree = ast.parse((ROOT / 'agent' / 'sb.py').read_text(encoding='utf-8'))
        asked = {'change_list', 'change_diff', 'pull_request', 'pull_request_open'}
        ws_asked = {'ws_probe', 'ws_have', 'ws_snapshot', 'ws_apply', 'ws_verify', 'ws_drop', 'ws_guard', 'project_status'}
        # (ws_apply: a first copy has no checkout there yet, so it reads the bundle in a scratch folder of its own)
        self.assertEqual(users(tree, '_git_exe'), {'_change_open', '_ws_open', '_git_run', 'ws_apply'})
        self.assertEqual(users(tree, '_git_run'), {
            '_wt_default_base', '_wt_status_info', '_wt_commit', 'wt_create', 'wt_base',
            'wt_merge', 'wt_remove', 'wt_bundle', 'wt_fetch', '_wt_conflict_copies',
        })
        self.assertEqual(users(tree, '_Git'), {'_change_open', '_ws_open', '_git_run', 'ws_apply', '_tidy_snapshots'})
        self.assertEqual(users(tree, '_tidy_snapshots'), {'ws_apply'})
        self.assertEqual(users(tree, '_change_open'), asked | {'_idea_chat', '_idea_revision', '_idea_line', '_folder_checks'})
        self.assertEqual(users(tree, '_folder_checks'), {'_idea_chat'})
        self.assertEqual(users(tree, '_idea_revision'), {'_idea_line', '_idea_chat', '_idea_clip'})
        self.assertEqual(users(tree, '_idea_clip'), {'_idea_chat'})
        self.assertEqual(users(tree, '_idea_line'), {'_idea_chat'})
        self.assertEqual(users(tree, '_idea_chat'), {'chat_evidence'})
        self.assertEqual(users(tree, 'chat_evidence'), {'rpc_changes'})
        self.assertEqual(users(tree, '_ws_open'), ws_asked)
        for name in asked:
            self.assertEqual(users(tree, name), {'rpc_changes'}, name)
        for name in ws_asked:
            # (a copy that moved is paused or let go in the same step that makes or drops it)
            more = {'ws_apply', 'ws_drop'} if name == 'ws_guard' else set()
            self.assertEqual(users(tree, name), {'rpc_workspace'} | more, name)
        self.assertEqual({u for u in users(tree, 'exe') if u.startswith('_Git.')}, {'_Git.__init__', '_Git.run'})
        for opener in ('_change_open', '_ws_open', '_git_run', 'ws_apply'):
            opens = next(n for n in tree.body if isinstance(n, ast.FunctionDef) and n.name == opener)
            gets = [n for n in ast.walk(opens) if isinstance(n, ast.Call) and any(isinstance(a, ast.Name) and a.id == 'exe' for a in n.args)]
            self.assertEqual([n.func.id for n in gets], ['_Git'], f'what _git_exe found in {opener} goes to _Git and nowhere else')


if __name__ == '__main__':
    unittest.main()
