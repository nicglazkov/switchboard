"""scripts/model-notes/timer.py: setting up the daily timer, twice, switching it off and removing it. The home folder, launchctl,
gh, ssh-keygen, Claude Code and the repository are all stand-ins, so no key, timer or push is real."""
import contextlib, io, json, os, plistlib, shlex, shutil, subprocess, sys, tempfile, time, unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]
HOME = ROOT / 'scripts' / 'model-notes'
HERE = (HOME / 'timer.py').exists() and os.name != 'nt' and shutil.which('git')
if HERE:
    sys.path.insert(0, str(HOME))
    import keepnotes, timer  # noqa: E402
    RAN = timer.ran

TOOLS = {
    'launchctl': '''case "$1" in
print) [ -e "$T/loaded" ];;
bootstrap) cp "$3" "$T/loaded"; echo on >> "$T/calls";;
bootout) rm "$T/loaded"; echo off >> "$T/calls";;
esac''',
    'gh': 'for f; do :; done; cat "$T/rules-${f##*/}"',
    'ssh-keygen': '''for f; do :; done
echo made >> "$T/keys"; echo private > "$f"; echo public > "$f.pub"''',
    'claude': '''echo '{"email": "jane@example.com"}' ''',
}
# What GitHub's rules do, and what it says then.
HOOK = '''#!/bin/sh
[ "$1" = refs/heads/model-notes ] || [ -e "%s/open" ] && exit 0
echo "error: GH013: Repository rule violations found for $1." >&2
exit 1
'''


@unittest.skipUnless(HERE, 'needs git and the script, which the public copy does not have')
class TimerTest(unittest.TestCase):
    def setUp(self):
        t = tempfile.TemporaryDirectory()
        self.addCleanup(t.cleanup)
        self.dir = Path(t.name).resolve()
        self.home, bin_ = self.dir / 'home', self.dir / 'bin'
        (self.home / '.config' / 'switchboard').mkdir(parents=True)
        (self.home / '.config' / 'switchboard' / 'public-denylist.txt').write_text('secretname\n')
        bin_.mkdir()
        for name, text in TOOLS.items():
            (bin_ / name).write_text(f'#!/bin/sh\nT={self.dir}\n{text}\n')
            (bin_ / name).chmod(0o755)
        for branch in ('main', timer.TEST):
            self.rules(branch, 'creation', 'update', 'deletion')
        self.rules('model-notes', 'deletion', 'non_fast_forward')
        self.policy()
        self.rulesets()
        self.checkout, self.repo = self.dir / 'checkout', self.dir / 'public.git'
        for part in timer.PARTS:
            shutil.copytree(ROOT / part, self.checkout / part, ignore=shutil.ignore_patterns('__pycache__'))
        self.git('init', '-q', cwd=self.checkout)
        self.commit()
        work = self.dir / 'work'
        (work / 'v1').mkdir(parents=True)
        shutil.copy(ROOT / 'server' / 'model_notes.json', work / 'v1')
        self.git('init', '-q', '-b', 'model-notes', cwd=work)
        self.git('add', '.', cwd=work)
        self.git('commit', '-qm', 'notes', cwd=work)
        self.git('clone', '-q', '--bare', str(work), str(self.repo))
        (self.repo / 'hooks').mkdir(exist_ok=True)
        (self.repo / 'hooks' / 'update').write_text(HOOK % self.dir)
        (self.repo / 'hooks' / 'update').chmod(0o755)
        path = f'{bin_}:{os.environ["PATH"]}'
        for p in (mock.patch.dict(os.environ, HOME=str(self.home), PATH=path), mock.patch.object(timer, 'PATH', path),
                  mock.patch.object(timer, 'ROOT', self.checkout), mock.patch.object(timer, 'ADDRESS', str(self.repo)),
                  mock.patch.object(timer, 'REPO', 'acme/app'), mock.patch.object(timer.sys, 'platform', 'darwin')):
            p.start()
            self.addCleanup(p.stop)
        self.p = timer.places()
        self.patch('PROOF_SECONDS', 0)
        self.runs()

    def patch(self, name, value):
        p = mock.patch.object(timer, name, value)
        p.start()
        self.addCleanup(p.stop)

    def runs(self, *runs, jobs=0):
        """What GitHub says ran, for any commit."""
        self.patch('ran', lambda gh, commit, real=RAN: real(gh, 'x'))
        (self.dir / 'rules-runs?head_sha=x').write_text(json.dumps({'workflow_runs': list(runs)}))
        (self.dir / 'rules-jobs').write_text(json.dumps({'total_count': jobs}))

    def branch(self):
        return self.git('ls-tree', '-r', '--name-only', 'model-notes', cwd=self.repo).split()

    def proved(self):
        self.assertEqual(self.do('setup')[0], 2)
        code, out = self.do('prove')
        self.assertEqual(code, 0, out)

    def git(self, *a, cwd=None):
        return subprocess.run(['git', '-c', 'user.name=x', '-c', 'user.email=x@example.com', *a], cwd=cwd or self.dir, check=True, capture_output=True, text=True).stdout

    def commit(self):
        self.git('add', '-A', cwd=self.checkout)
        self.git('commit', '-qm', 'x', cwd=self.checkout)

    def rules(self, branch, *kinds):
        (self.dir / f'rules-{branch}').write_text(json.dumps([{'type': k} for k in kinds]))

    def policy(self, **other):
        d = {**json.loads((HOME / 'github' / 'workflows.json').read_text()), 'id': 7, **other}
        (self.dir / 'rules-policies').write_text(json.dumps({'total_count': 1, 'policies': [{'id': 7, 'name': d['name']}]}))
        (self.dir / 'rules-7').write_text(json.dumps(d))

    def rulesets(self, **other):
        rows = []
        for i, name in enumerate(timer.ghrules.ALL, 101):
            d = {**timer.ghrules.wanted(name), 'id': i, **other.get(name.replace('-', '_'), {})}
            rows.append({'id': i, 'name': d['name']})
            (self.dir / f'rules-{i}').write_text(json.dumps(d))
        (self.dir / 'rules-rulesets?per_page=100').write_text(json.dumps(rows))

    def do(self, what):
        out = io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(out):
            code = timer.main([what])
        return code, out.getvalue()

    def stopped(self, why):
        code, out = self.do('setup')
        self.assertEqual((code, why in out), (1, True), out)
        self.assertFalse((self.dir / 'loaded').exists())

    def test_setup_twice_off_and_remove(self):
        self.proved()
        self.assertEqual(self.do('setup')[0], 0)
        job = plistlib.loads((self.dir / 'loaded').read_bytes())
        self.assertEqual((job['RunAtLoad'], job['StartCalendarInterval'], job['ProgramArguments'][1:]),
                         (False, timer.AT, [str(self.p['copy'] / 'scripts/model-notes/keepnotes.py'), 'run']))
        self.assertEqual([self.p[k].stat().st_mode & 0o777 for k in ('key', 'settings', 'state')], [0o600, 0o600, 0o700])
        mine = dict(json.loads(self.p['settings'].read_text()), max=2)
        self.p['settings'].write_text(json.dumps(mine))
        (self.checkout / 'server' / 'extra.py').write_text('')
        self.commit()
        code, out = self.do('setup')
        self.assertEqual(code, 0, out)
        self.assertTrue((self.p['copy'] / 'server' / 'extra.py').exists())
        self.assertEqual(json.loads(self.p['settings'].read_text()), mine)
        self.assertEqual((self.dir / 'keys').read_text(), 'made\n')
        self.assertEqual((self.dir / 'calls').read_text().split(), ['on', 'off', 'on'])
        self.assertEqual(self.git('for-each-ref', '--format=%(refname)', cwd=self.repo).split(), ['refs/heads/model-notes'])
        for _ in range(2):
            self.assertEqual(self.do('off')[0], 0)
            self.assertEqual([(self.dir / 'loaded').exists(), self.p['plist'].exists(), self.p['key'].exists(), self.p['copy'].exists()], [False, False, True, True])
        for _ in range(2):
            self.assertEqual(self.do('remove')[0], 0)
        self.assertEqual([f.name for f in (self.home / '.config' / 'switchboard').iterdir()], ['public-denylist.txt'])
        self.assertFalse(self.p['state'].exists())

    def test_a_key_github_does_not_have_yet(self):
        self.repo.rename(self.dir / 'away')
        self.stopped('another reason')
        real = keepnotes.git

        def git(cfg, *a, **kw):
            try:
                return real(cfg, *a, **kw)
            except keepnotes.Fail as e:
                e.said = 'git@github.com: Permission denied (publickey).'
                raise
        with mock.patch.object(keepnotes, 'git', git):
            code, out = self.do('setup')
        self.assertEqual((code, 'deploy-key add' in out, (self.dir / 'loaded').exists()), (2, True, False), out)
        (self.dir / 'away').rename(self.repo)
        self.proved()
        self.assertEqual(self.do('setup')[0], 0)
        self.assertEqual((self.dir / 'keys').read_text(), 'made\n')

    def test_without_the_rules_there_is_not_even_a_key(self):
        for branch, kinds in (('main', ['deletion', 'non_fast_forward']), (timer.TEST, []), ('model-notes', ['update'])):
            with self.subTest(branch):
                f = self.dir / f'rules-{branch}'
                before = f.read_text()
                self.rules(branch, *kinds)
                self.stopped('rules')
                f.write_text(before)
        (self.dir / 'rules-main').unlink()
        self.stopped('did not say')
        self.assertFalse(self.p['key'].exists())

    def test_without_the_workflow_policy_nothing_starts(self):
        def rule(*events):
            return [{'type': 'restrict_action_events', 'parameters': {'allowed_events': list(events)}}]
        for other in ({'enforcement': 'disabled'}, {'rules': rule('pull_request', 'push')}, {'rules': []},
                      {'conditions': {'workflow_path': {'include': ['.github/workflows/ci.yml'], 'exclude': []}}}):
            with self.subTest(other):
                self.policy(**other)
                self.stopped('starts no workflow')
        (self.dir / 'rules-policies').write_text('{"total_count": 0, "policies": []}')
        self.stopped('starts no workflow')
        (self.dir / 'rules-policies').unlink()
        self.stopped('did not say')
        self.assertFalse(self.p['key'].exists())

    def test_rules_that_do_not_hold(self):
        (self.dir / 'open').touch()
        self.stopped('do not hold')
        self.assertEqual(self.git('for-each-ref', '--format=%(refname)', cwd=self.repo).split(), ['refs/heads/model-notes'])

    def test_a_push_that_fails_for_another_reason_proves_nothing(self):
        (self.repo / 'hooks' / 'update').write_text('#!/bin/sh\nexit 1\n')
        self.stopped('did not say that it is because of the rules')

    def test_the_proof(self):
        self.assertEqual(self.do('prove')[0], 1)  # no key yet
        code, out = self.do('setup')
        self.assertEqual((code, 'timer.py prove' in out, (self.dir / 'loaded').exists()), (2, True, False), out)
        # One GitHub lists but turned down is fine, one with a job or still going isn't.
        for run, jobs, code in (({'status': 'completed', 'conclusion': 'failure'}, 1, 1), ({'status': 'queued', 'conclusion': None}, 0, 1),
                                ({'status': 'completed', 'conclusion': 'success'}, 0, 1), ({'status': 'completed', 'conclusion': 'failure'}, 0, 0)):
            with self.subTest(run=run, jobs=jobs):
                self.runs(dict(run, id=5), jobs=jobs)
                got, out = self.do('prove')
                self.assertEqual((got, 'does not hold' in out, self.p['proved'].exists()), (code, bool(code), not code), out)
                self.assertEqual(self.branch(), ['v1/model_notes.json'])
        self.assertIn('echo hello', self.git('show', 'model-notes~1:' + timer.PROOF, cwd=self.repo))
        self.assertEqual(self.do('setup')[0], 0)
        self.do('off')
        self.runs({'id': 5, 'status': 'queued', 'conclusion': None})  # it started after prove was done
        self.stopped('does not hold')
        self.assertFalse(self.p['proved'].exists())
        self.runs()
        (self.dir / 'rules-runs?head_sha=x').unlink()  # no answer proves nothing, and the file goes all the same
        got, out = self.do('prove')
        self.assertEqual((got, 'proves nothing' in out, self.p['proved'].exists(), self.branch()), (1, True, False, ['v1/model_notes.json']), out)

    def test_a_proof_that_was_killed_halfway(self):
        self.assertEqual(self.do('setup')[0], 2)
        work = self.dir / 'work'
        (work / timer.PROOF).parent.mkdir(parents=True)
        (work / timer.PROOF).write_text(timer.HELLO)
        self.git('add', '.', cwd=work)
        self.git('commit', '-qm', 'x', cwd=work)
        self.git('push', '-q', str(self.repo), 'model-notes', cwd=work)
        self.assertEqual(self.do('prove')[0], 0)
        self.assertEqual(self.branch(), ['v1/model_notes.json'])

    def test_what_else_stops_it(self):
        self.proved()
        (self.checkout / 'server' / 'extra.py').write_text('')
        self.stopped('not committed')
        (self.checkout / 'server' / 'extra.py').unlink()
        (self.home / '.config' / 'switchboard' / 'public-denylist.txt').write_text('')
        self.stopped('private words')

    def test_not_while_a_run_is_going(self):
        self.p['state'].mkdir(parents=True)
        with keepnotes.alone({'state': str(self.p['state'])}):
            self.stopped('a run is going')
            self.assertEqual(self.do('remove')[0], 1)

    def fake_git(self, text):
        (self.dir / 'bin' / 'git').write_text(f'#!/bin/sh\nT={self.dir}\n{text}\n')
        (self.dir / 'bin' / 'git').chmod(0o755)

    def test_only_the_one_key_and_only_github(self):
        self.fake_git('echo "$GIT_SSH_COMMAND"')
        said = keepnotes.git({'key': '/k', 'repo': 'git@github.com:acme/app.git'}, 'fetch')
        for part in ('-F /dev/null', 'IdentitiesOnly=yes', 'IdentityAgent=none'):
            self.assertIn(part, said)
        for repo in ('/a/folder', None):
            self.assertNotIn('HostName', keepnotes.git({'key': '/k', 'repo': repo}, 'fetch'))
        if not shutil.which('ssh'):
            return
        args = shlex.split(said)
        r = subprocess.run([args[0], '-G', *args[1:], 'git@github.com'], capture_output=True, text=True, check=True)  # only shows what it would do
        got = dict(line.split(' ', 1) for line in r.stdout.splitlines() if ' ' in line)
        # the only one, though there is no such file
        self.assertEqual([line for line in r.stdout.splitlines() if line.startswith('identityfile ')], ['identityfile /k'])
        self.assertEqual((got['hostname'], got['port'], got['hostkeyalias'], got['globalknownhostsfile']),
                         ('ssh.github.com', '443', 'github.com', '/dev/null'))
        self.assertIn(got['stricthostkeychecking'], ('yes', 'true'))
        self.assertEqual(Path(got['userknownhostsfile'].strip('"')).resolve(), HOME / 'github' / 'known_hosts')

    def test_github_that_does_not_answer(self):
        self.fake_git('sleep 30 & echo $! > "$T/pid"; wait')
        with mock.patch.object(keepnotes, 'GIT_SECONDS', 1), self.assertRaisesRegex(keepnotes.NoAnswer, 'no answer after 1 second'):
            start = time.monotonic()
            keepnotes.git({'key': None}, 'push')
        self.assertLess(time.monotonic() - start, 10)  # its ssh is ended too, or this would wait for it
        self.fake_git('echo "ssh: connect to host ssh.github.com port 443: Operation timed out" >&2; exit 128')
        self.stopped('GitHub cannot be reached')
        self.fake_git('echo "Host key verification failed." >&2; exit 128')
        self.stopped('known_hosts')

    def test_a_rule_that_lets_the_owner_through(self):
        for name in timer.ghrules.ALL:
            for change, why in (({'bypass_actors': [{'actor_type': 'RepositoryRole', 'actor_id': 5}]}, 'that the file does not'), ({'enforcement': 'disabled'}, 'not active'),
                                ({'bypass_actors': None}, 'does not say'), ({'rules': []}, 'not what the file says')):
                with self.subTest(name=name, why=why):
                    self.rulesets(**{name.replace('-', '_'): change})
                    self.stopped(why)
        (self.dir / 'rules-rulesets?per_page=100').write_text('[]')
        self.stopped('is missing')
        self.assertFalse(self.p['key'].exists())

    def test_the_rules_leave_the_key_one_branch(self):
        d = {f.stem: json.loads(f.read_text()) for f in (HOME / 'github').glob('*.json')}
        own = ['refs/heads/' + keepnotes.BRANCH]
        self.assertEqual((d['branches']['conditions']['ref_name'], d['tags']['conditions']['ref_name'], d['notes-branch']['conditions']['ref_name']),
                         ({'include': ['~ALL'], 'exclude': own}, {'include': ['~ALL'], 'exclude': []}, {'include': own, 'exclude': []}))
        for k in ('branches', 'tags'):
            self.assertEqual({r['type'] for r in d[k]['rules']}, timer.CLOSED)
        self.assertEqual([(k, timer.ghrules.through(timer.ghrules.wanted(k))) for k in timer.ghrules.ALL],
                         [('branches', {('Integration', 29110)}), ('tags', set()), ('notes-branch', set())])
        self.assertNotIn('push', d['workflows']['rules'][0]['parameters']['allowed_events'])


if __name__ == '__main__':
    unittest.main()
