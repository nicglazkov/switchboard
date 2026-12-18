"""Shared context between Claude Code and Codex (the setup_shared_context setting): a Codex chat starts with what a
Claude chat in the same folder would know, and a Claude chat with what a Codex chat would. Everything is read from
disk at the chat's SessionStart hook; nothing is written, so these tests also check no file appears."""
import json, os, re, sys, tempfile, unittest
from pathlib import Path
from tests.helpers import fresh_sb, sb_options
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'server'))
import options  # noqa: E402

SID = '01a281a7-9056-7752-a151-c2a76d1ed775'


def skill(folder, name, desc):
    Path(folder).mkdir(parents=True, exist_ok=True)
    (Path(folder) / 'SKILL.md').write_text(f'---\nname: {name}\ndescription: {desc}\n---\nDo the thing.\n')


class Base(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.home = self.tmp / 'home'
        self.cdir = self.home / '.claude'
        self.cdir.mkdir(parents=True)
        self.old = {k: os.environ.get(k) for k in ('SB_USER_HOME', 'SB_CLAUDE_DIR', 'SB_USER_CODEX_HOME')}
        os.environ['SB_USER_HOME'] = str(self.home)
        os.environ['SB_CLAUDE_DIR'] = str(self.cdir)
        os.environ.pop('SB_USER_CODEX_HOME', None)
        self.sb = fresh_sb(self.tmp)
        sb_options(self.sb, setup_shared_context=True)
        self.repo = self.home / 'code' / 'app'
        (self.repo / '.git').mkdir(parents=True)
        self.sub = self.repo / 'web'
        self.sub.mkdir()
        self.codex_home = self.home / '.codex-work'  # a Switchboard Codex account
        self.codex_home.mkdir()

    def tearDown(self):
        for k, v in self.old.items():
            if v is None:
                os.environ.pop(k, None)
            else:
                os.environ[k] = v

    def files(self):
        return sorted(str(p) for p in self.home.rglob('*'))

    def for_codex(self, cwd=None):
        return self.sb.shared_context('codex', str(cwd or self.sub), str(self.codex_home))

    def for_claude(self, cwd=None):
        return self.sb.shared_context('claude', str(cwd or self.sub))


class ForCodexTest(Base):
    def test_off_by_default_and_when_turned_off(self):
        (self.repo / 'CLAUDE.md').write_text('Use tabs.')
        sb_options(self.sb)
        self.assertIsNone(self.for_codex())
        self.assertIsNone(self.for_claude())
        self.assertNotIn('setup_shared_context', [k for k in options.KEYS if options.clean({}).get(k)])

    def test_nothing_to_share(self):
        self.assertIsNone(self.for_codex())
        self.assertIsNone(self.for_claude())

    def test_claude_files_root_to_folder_with_imports(self):
        (self.cdir / 'CLAUDE.md').write_text('GLOBAL rule. See @notes/style.md')
        (self.cdir / 'notes').mkdir()
        (self.cdir / 'notes' / 'style.md').write_text('STYLE from import, and @deeper.md')
        (self.cdir / 'notes' / 'deeper.md').write_text('DEEPER import')
        (self.repo / 'CLAUDE.md').write_text('REPO rule. Write to ops@example.com, `@not-an-import.md`')
        (self.repo / 'CLAUDE.local.md').write_text('LOCAL note')
        (self.sub / 'CLAUDE.md').write_text('SUB rule')
        before = self.files()
        t = self.for_codex()
        for want in ('GLOBAL rule', 'STYLE from import', 'DEEPER import', 'REPO rule', 'LOCAL note', 'SUB rule'):
            self.assertIn(want, t)
        self.assertLess(t.index('GLOBAL rule'), t.index('REPO rule'))
        self.assertLess(t.index('REPO rule'), t.index('SUB rule'))
        self.assertEqual(self.files(), before)  # nothing written

    def test_not_above_the_repository(self):
        (self.home / 'code' / 'CLAUDE.md').write_text('OUTSIDE the repo')
        (self.repo / 'CLAUDE.md').write_text('REPO rule')
        t = self.for_codex()
        self.assertIn('REPO rule', t)
        self.assertNotIn('OUTSIDE', t)

    def test_what_codex_reads_anyway_is_left_out(self):
        (self.repo / 'AGENTS.md').write_text('Shared rules.')
        os.symlink(self.repo / 'AGENTS.md', self.repo / 'CLAUDE.md')  # one file for both
        (self.sub / 'AGENTS.md').write_text('SUB agents')
        (self.sub / 'CLAUDE.md').write_text('@AGENTS.md\n')  # Claude Code importing the AGENTS file
        self.assertIsNone(self.for_codex())

    def test_different_claude_and_agents_files_both_count(self):
        (self.repo / 'AGENTS.md').write_text('Codex rules.')
        (self.repo / 'CLAUDE.md').write_text('CLAUDE extra. @AGENTS.md')
        t = self.for_codex()
        self.assertIn('CLAUDE extra', t)
        self.assertNotIn('Codex rules.', t)  # the import of what Codex already reads is not repeated

    def test_rules(self):
        rules = self.repo / '.claude' / 'rules'
        rules.mkdir(parents=True)
        (rules / 'always.md').write_text('ALWAYS rule')
        (rules / 'api.md').write_text('---\npaths: src/api/**\n---\nAPI-ONLY rule')
        t = self.for_codex()
        self.assertIn('ALWAYS rule', t)
        self.assertNotIn('API-ONLY rule', t)
        self.assertIn(str(rules / 'api.md'), t)
        self.assertIn('src/api/**', t)

    def test_memory_of_the_folder_and_of_a_worktree(self):
        mem = self.cdir / 'projects' / re.sub(r'[^A-Za-z0-9]', '-', str(self.repo)) / 'memory'
        mem.mkdir(parents=True)
        (mem / 'MEMORY.md').write_text('- [Deploy](deploy.md) - how deploys go\n')
        self.assertIn('how deploys go', self.for_codex(self.repo))
        self.assertIn(str(mem), self.for_codex(self.repo))
        wt = self.repo / '.claude' / 'worktrees' / 'feat'
        wt.mkdir(parents=True)
        (wt / '.git').write_text(f'gitdir: {self.repo}/.git/worktrees/feat\n')
        self.assertIn('how deploys go', self.for_codex(wt))

    def test_skills_user_project_and_plugins(self):
        skill(self.cdir / 'skills' / 'deploy', 'deploy', 'Ship the app')
        skill(self.repo / '.claude' / 'skills' / 'lint', 'lint', 'Lint this repo')
        plug = self.tmp / 'plugcache' / 'tools' / '1.0'
        skill(plug / 'skills' / 'review', 'review', 'Review a change')
        skill(self.tmp / 'plugcache' / 'off' / 'skills' / 'hidden', 'hidden', 'A plugin that is off')
        (self.cdir / 'plugins').mkdir()
        (self.cdir / 'plugins' / 'installed_plugins.json').write_text(json.dumps({'version': 2, 'plugins': {
            'tools@market': [{'scope': 'user', 'installPath': str(plug)}],
            'off@market': [{'scope': 'user', 'installPath': str(self.tmp / 'plugcache' / 'off')}]}}))
        (self.cdir / 'settings.json').write_text(json.dumps({'enabledPlugins': {'tools@market': True, 'off@market': False}}))
        t = self.for_codex()
        self.assertIn('deploy: Ship the app', t)
        self.assertIn('lint: Lint this repo', t)
        self.assertIn('tools:review: Review a change', t)
        self.assertNotIn('hidden', t)
        self.assertIn(str(self.cdir / 'skills' / 'deploy' / 'SKILL.md'), t)

    def test_the_users_own_codex_instructions_come_along(self):
        (self.home / '.codex').mkdir()
        (self.home / '.codex' / 'AGENTS.md').write_text('MY CODEX rules')
        self.assertIn('MY CODEX rules', self.for_codex())
        # a chat in the user's own Codex folder reads that file itself
        self.assertIsNone(self.sb.shared_context('codex', str(self.sub), str(self.home / '.codex')))

    def test_too_big_is_named_not_inlined(self):
        (self.repo / 'CLAUDE.md').write_text('A' * 20000)
        (self.sub / 'CLAUDE.md').write_text('B' * 20000)
        t = self.for_codex()
        self.assertLess(len(t), 31000)
        self.assertIn(str(self.sub / 'CLAUDE.md'), t)
        self.assertIn('Read each file', t)

    def test_codex_hook_answers_session_start(self):
        sb = self.sb
        sb.codex_account_of_home = lambda h: 'work' if h == str(self.codex_home) else None
        sb.account_agent = lambda a: 'codex'
        (self.repo / 'CLAUDE.md').write_text('REPO rule')
        env = {'CODEX_HOME': str(self.codex_home)}
        out = sb.codex_hook({'hook_event_name': 'SessionStart', 'session_id': SID, 'cwd': str(self.sub),
                             'source': 'startup'}, 1000.0, env=env, ping=lambda e: None)
        self.assertEqual(out['hookSpecificOutput']['hookEventName'], 'SessionStart')
        self.assertIn('REPO rule', out['hookSpecificOutput']['additionalContext'])
        sb_options(sb)
        out = sb.codex_hook({'hook_event_name': 'SessionStart', 'session_id': SID, 'cwd': str(self.sub)}, 1001.0,
                            env=env, ping=lambda e: None)
        self.assertIsNone(out)


class ForClaudeTest(Base):
    def test_agents_files_and_codex_skills(self):
        (self.home / '.codex' / 'skills').mkdir(parents=True)
        (self.home / '.codex' / 'AGENTS.md').write_text('CODEX GLOBAL')
        skill(self.home / '.codex' / 'skills' / 'fmt', 'fmt', 'Format code')
        skill(self.home / '.agents' / 'skills' / 'bench', 'bench', 'Run benchmarks')
        skill(self.repo / '.agents' / 'skills' / 'seed', 'seed', 'Seed the db')
        skill(self.cdir / 'skills' / 'bench', 'bench', 'Claude has its own')
        (self.repo / 'AGENTS.md').write_text('REPO AGENTS')
        (self.sub / 'AGENTS.override.md').write_text('SUB OVERRIDE')
        (self.sub / 'AGENTS.md').write_text('SUB plain, not read by Codex')
        before = self.files()
        t = self.for_claude()
        for want in ('CODEX GLOBAL', 'REPO AGENTS', 'SUB OVERRIDE', 'fmt: Format code', 'seed: Seed the db'):
            self.assertIn(want, t)
        self.assertNotIn('SUB plain', t)
        self.assertNotIn('Run benchmarks', t)  # Claude has a skill of that name
        self.assertLessEqual(len(t), 9500)
        self.assertEqual(self.files(), before)

    def test_what_claude_reads_anyway_is_left_out(self):
        (self.cdir / 'CLAUDE.md').write_text('same everywhere')
        (self.home / '.codex').mkdir()
        os.symlink(self.cdir / 'CLAUDE.md', self.home / '.codex' / 'AGENTS.md')
        (self.repo / 'AGENTS.md').write_text('Shared')
        (self.repo / 'CLAUDE.md').write_text('See @AGENTS.md for the rules.')
        (self.sub / 'AGENTS.md').write_text('Same text')
        (self.sub / 'CLAUDE.md').write_text('Same text\n')
        self.assertIsNone(self.for_claude())

    def test_claude_hook_adds_it_at_session_start(self):
        sb = self.sb
        (self.repo / 'AGENTS.md').write_text('REPO AGENTS')
        out = sb.handle_hook({'hook_event_name': 'SessionStart', 'session_id': SID, 'cwd': str(self.sub),
                              'source': 'startup', 'transcript_path': str(self.tmp / 't.jsonl')}, 1000.0, None,
                             spawn=lambda *a, **k: None, notify=lambda *a, **k: None)
        self.assertIn('REPO AGENTS', json.dumps(out))
        sb_options(sb)
        out = sb.handle_hook({'hook_event_name': 'SessionStart', 'session_id': SID, 'cwd': str(self.sub),
                              'source': 'startup', 'transcript_path': str(self.tmp / 't.jsonl')}, 1001.0, None,
                             spawn=lambda *a, **k: None, notify=lambda *a, **k: None)
        self.assertNotIn('REPO AGENTS', json.dumps(out))


class CodexChromeTest(Base):
    """Claude in Chrome in a Codex chat: Claude Code's own browser tools server, given to that one run."""

    def test_flags(self):
        exe = self.tmp / 'bin' / 'claude'
        exe.parent.mkdir()
        exe.write_text('#!/bin/sh\n')
        self.sb._claude_exe = lambda: str(exe)
        f = self.sb.codex_flags({'chrome': True})
        self.assertEqual(f, ['-c', f'mcp_servers.claude_in_chrome.command="{exe}"',
                             '-c', 'mcp_servers.claude_in_chrome.args=["--claude-in-chrome-mcp"]',
                             '-c', 'mcp_servers.claude_in_chrome.startup_timeout_sec=30',
                             '-c', 'mcp_servers.claude_in_chrome.tool_timeout_sec=300'])
        self.assertEqual(self.sb.codex_flags({}), [])
        self.assertEqual(self.sb.codex_opts({'chrome': True}), {'chrome': True})
        self.assertEqual(self.sb.codex_argv({'cwd': '/w', 'opts': {'chrome': True}, 'resume': SID}, 'codex')[5:7],
                         ['-c', f'mcp_servers.claude_in_chrome.command="{exe}"'])  # a resume keeps it
        self.sb._claude_exe = lambda: str(self.tmp / 'nowhere' / 'claude')
        self.assertEqual(self.sb.codex_flags({'chrome': True}), [])  # no Claude Code here: nothing to add
        with self.assertRaises(ValueError):
            self.sb.codex_opts({'chrome': 'yes'})


class OptionTest(unittest.TestCase):
    def test_starts_off_even_on_a_server_that_ran_before(self):
        opts, _, _ = options.migrate({}, True)
        self.assertFalse(opts['setup_shared_context'])
        self.assertTrue(opts['setup_explore_agent'])
        opts, _, _ = options.migrate({}, False)
        self.assertFalse(opts['setup_shared_context'])

    def test_shown_in_settings(self):
        v = options.view({'setup_shared_context': True}, False)
        o = next(o for o in v['options'] if o['key'] == 'setup_shared_context')
        self.assertTrue(o['on'])
        self.assertEqual(o['kind'], 'setup')


if __name__ == '__main__':
    unittest.main()
