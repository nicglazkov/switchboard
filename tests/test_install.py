import json, os, re, shutil, subprocess, sys, tempfile, unittest
from pathlib import Path
from unittest import mock
from tests.helpers import fresh_sb, sb_options

SETUP_ON = dict(setup_subagent_rule=True, setup_explore_agent=True, setup_compact_window=True)

class InstallTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp(); self.sb = fresh_sb(self.tmp)
        self.home = Path(self.tmp) / 'home'; (self.home / '.claude').mkdir(parents=True)
        self.settings = self.home / '.claude' / 'settings.json'
        self.settings.write_text(json.dumps({
            'model': 'opus', 'env': {'KEEP': '1'},
            'statusLine': {'type': 'command', 'command': 'printf old'},
            'hooks': {'SessionStart': [{'hooks': [{'type': 'command', 'command': 'other-tool start'}]}]}}))
        (self.home / '.claude' / 'CLAUDE.md').write_text('# Global\n')

    @unittest.skipIf(os.name == 'nt', 'desktop removal uses the Windows uninstaller there')
    def test_reviewed_removal_needs_an_idle_computer(self):
        run = mock.Mock(return_value=mock.Mock(stdout=f'{os.getpid()} check'))
        self.assertTrue(self.sb.removal_idle(self.home, run))
        for cmd in ('claude', 'codex', 'agy', 'opencode', 'copilot', 'python3 sb.py acp-run'):
            run.return_value.stdout = f'{os.getpid()} check\n999999 /bin/{cmd} start'
            self.assertFalse(self.sb.removal_idle(self.home, run))
        run.return_value.stdout = ''
        self.assertFalse(self.sb.removal_idle(self.home, run))
        run.return_value.stdout = f'{os.getpid()} check'
        queue = self.sb.paths_q()['queue'] / 'one.json'
        queue.write_text('{}')
        self.assertFalse(self.sb.removal_idle(self.home, run))
        queue.unlink()
        for pending in (queue.with_suffix('.claimed'), self.sb._asks_dir() / 'two.voice'):
            pending.touch()
            self.assertFalse(self.sb.removal_idle(self.home, run))
            pending.rename(pending.with_suffix('.result.json'))
            self.assertTrue(self.sb.removal_idle(self.home, run))
        later = self.home / '.local/share/switchboard/later.json'
        later.parent.mkdir(parents=True, exist_ok=True)
        later.write_text('{"items":[{"state":"waiting"}]}')
        self.assertFalse(self.sb.removal_idle(self.home, run))

        later.unlink()
        jobs = later.with_name('jobs.json')
        for state in ({'state': 'started'}, {'state': 'error', 'unclear': True}, {'state': 'error', 'maybe_sent': True}):
            jobs.write_text(json.dumps({'job': state}))
            self.assertFalse(self.sb.removal_idle(self.home, run))
        jobs.write_text('{"job":{"state":"done"}}')
        self.assertTrue(self.sb.removal_idle(self.home, run))

    def test_reviewed_removal_requires_every_account_and_no_remaining_hooks(self):
        sb = self.sb
        path = sb.accounts_file()
        path.parent.mkdir(parents=True, exist_ok=True)
        with mock.patch.object(sb, 'user_home', return_value=self.home):
            for doc in ({}, {'accounts': [None]}, {'accounts': [{'id': 'work'}]}):
                path.write_text(json.dumps(doc))
                self.assertFalse(sb.removal_files_ok(self.home, {}))
            path.write_text('{"accounts":[]}')
            self.assertTrue(sb.removal_detached(self.home))
            hooks = sb.merge_settings({}, sb.installed_sb_path(), sb.hook_python(self.home))
            self.settings.write_text(json.dumps(hooks))
            self.assertFalse(sb.removal_detached(self.home))

    def test_reviewed_removal_rechecks_work_and_all_files_before_writing(self):
        sb = self.sb
        mock_home = mock.patch.object(sb, 'user_home', return_value=self.home)
        mock_home.start()
        self.addCleanup(mock_home.stop)
        mcp = self.home / '.claude.json'
        doc = {'mcpServers': {'switchboard': sb.mcp_entry(sb.hook_python(self.home), sb.installed_sb_path())}}
        mcp.write_text(json.dumps(doc))
        before = self.settings.read_bytes()
        reviewed = {}
        self.assertTrue(sb.removal_files_ok(self.home, reviewed))
        digest = sb.removal_digest(reviewed)
        with mock.patch.object(sb, 'removal_idle', return_value=False):
            self.assertEqual(sb.remove_reviewed(self.home, digest), 2)
        self.assertEqual(json.loads(mcp.read_text()), doc)
        def edit_during_check(_home):
            mcp.write_text('{}')
            return True
        with mock.patch.object(sb, 'removal_idle', side_effect=edit_during_check):
            self.assertEqual(sb.remove_reviewed(self.home, digest), 2)
        with mock.patch.object(sb, 'removal_idle', return_value=True):
            self.assertEqual(sb.remove_reviewed(self.home, digest), 2)
        self.assertEqual(self.settings.read_bytes(), before)
        self.assertEqual(mcp.read_text(), '{}')

    def test_reviewed_writers_leave_a_replacement_alone(self):
        sb = self.sb
        expected = json.loads(self.settings.read_text())
        self.settings.write_text('{"statusLine":{"command":"my tool"}}')
        with self.assertRaises(ValueError):
            sb.uninstall_folder(self.settings.parent, expected)
        mcp = self.home / '.claude.json'
        mcp.write_text('{"mcpServers":{"switchboard":{"command":"my tool"}}}')
        with self.assertRaises(ValueError):
            sb.uninstall_mcp_at(mcp, {})
        self.assertIn('my tool', mcp.read_text())
        hooks = self.home / 'hooks.json'
        hooks.write_text('{"hooks":{"event":[{"hooks":[{"command":"my tool"}]}]}}')
        with self.assertRaises(ValueError):
            sb.remove_reviewed_codex(hooks, {})
        self.assertIn('my tool', hooks.read_text())
        self.assertIn('my tool', self.settings.read_text())

    def test_reviewed_removal_preserves_custom_hooks(self):
        sb = self.sb
        doc = sb.merge_settings({}, sb.installed_sb_path(), sb.hook_python(sb.user_home()))
        self.assertTrue(sb.removal_settings_ok(doc))
        hook = doc['hooks']['SessionStart'][0]['hooks'][0]
        hook['command'] = 'my-tool && ' + hook['command']
        self.assertFalse(sb.removal_settings_ok(doc))

    def test_merge_adds_everything(self):
        s = self.sb.merge_settings(json.loads(self.settings.read_text()), '/h/.claude/switchboard/sb.py', 'python3')
        self.assertNotIn('CLAUDE_CODE_AUTO_COMPACT_WINDOW', s['env'])  # opt-in: apply_setup adds it, never the merge
        self.assertEqual(s['env']['KEEP'], '1')
        self.assertEqual(s['statusLine']['command'], self.sb._fast_cmd("python3", "/h/.claude/switchboard/sb.py", "statusline"))
        for ev in ('UserPromptSubmit', 'SessionStart', 'SessionEnd'):
            cmds = [h['command'] for g in s['hooks'][ev] for h in g['hooks']]
            self.assertIn(self.sb._hook_cmd('python3', '/h/.claude/switchboard/sb.py', 'hook'), cmds)
        self.assertIn('other-tool start', [h['command'] for g in s['hooks']['SessionStart'] for h in g['hooks']])
        ss = [h for g in s['hooks']['SessionStart'] for h in g['hooks'] if 'sb.py' in h['command']][0]
        self.assertGreaterEqual(ss['timeout'], 120)

    def test_install_idempotent_and_preserves_other_hooks(self):
        sb_options(self.sb, **SETUP_ON)
        self.sb.install(home=self.home); self.sb.install(home=self.home)
        s = json.loads(self.settings.read_text())
        for ev in ('UserPromptSubmit', 'SessionStart', 'SessionEnd'):
            n = sum('sb.py hook' in h['command'] for g in s['hooks'][ev] for h in g['hooks'])
            self.assertEqual(n, 1, ev)
        self.assertEqual((self.home / '.claude' / 'CLAUDE.md').read_text().count('- Subagent models:'), 1)
        self.assertTrue((self.home / '.claude' / 'agents' / 'Explore.md').read_text().startswith('---\nname: Explore\n'))
        self.assertTrue(any(p.name.startswith('settings.json.bak-sb-') for p in (self.home / '.claude').iterdir()))
        self.assertTrue((self.home / '.claude' / 'switchboard' / 'statusline.prev.json').exists())

    def test_statusline_refreshes_while_idle(self):
        s = self.sb.merge_settings({}, '/h/sb.py', 'python3')
        self.assertEqual(s['statusLine']['refreshInterval'], self.sb.SL_REFRESH)

    def test_heal_statusline_adds_refresh_to_ours_only(self):
        old = {'model': 'opus', 'statusLine': {'type': 'command', 'command': 'python3 /h/.claude/switchboard/sb.py statusline', 'padding': 0}}
        self.settings.write_text(json.dumps(old))
        self.assertTrue(self.sb.heal_statusline(home=self.home))
        s = json.loads(self.settings.read_text())
        self.assertEqual(s['statusLine']['refreshInterval'], self.sb.SL_REFRESH)
        self.assertEqual(s['model'], 'opus')
        self.assertFalse(self.sb.heal_statusline(home=self.home))  # once
        self.settings.write_text(json.dumps({'statusLine': {'type': 'command', 'command': 'printf mine'}}))
        self.assertFalse(self.sb.heal_statusline(home=self.home))  # a user's own status line is left alone
        self.assertNotIn('refreshInterval', json.loads(self.settings.read_text())['statusLine'])

    def test_upgrade_statusline_keeps_interval_and_paths(self):
        path = '/a folder/sb.py'
        sl = dict(command=f'python3 "{path}" statusline', refreshInterval=42)
        self.settings.write_text(json.dumps(dict(statusLine=sl)))
        self.assertTrue(self.sb.heal_statusline(home=self.home))
        sl['command'] = self.sb._fast_cmd('python3', path, 'statusline')
        self.assertEqual(json.loads(self.settings.read_text())['statusLine'], sl)
        self.assertFalse(self.sb.heal_statusline(home=self.home))

    def test_hook_command_uses_forward_slashes(self):
        s = self.sb.merge_settings({}, 'C:\\Users\\you\\.claude\\switchboard\\sb.py', 'python')
        self.assertEqual(s['statusLine']['command'], self.sb._fast_cmd("python", "C:/Users/you/.claude/switchboard/sb.py", "statusline"))

    def test_switchboards_own_python_is_what_claude_code_is_told_to_run(self):
        # no Python of Switchboard's on this computer: the one on PATH, by name
        win, home = os.name == 'nt', self.home.as_posix()
        env = mock.patch.dict(os.environ, {'LOCALAPPDATA': str(self.home / 'AppData' / 'Local')})
        env.start()
        self.addCleanup(env.stop)
        self.sb.install(home=self.home)
        s = json.loads(self.settings.read_text())
        self.assertEqual(s['statusLine']['command'], self.sb._fast_cmd("python" if win else "python3", f"{home}/.claude/switchboard/sb.py", "statusline"))
        # the installer put one in place: hooks, status line and the MCP server name it by its full path
        own = self.home / ('AppData/Local/Switchboard/python/python.exe' if win else '.local/share/switchboard/python/bin/python3')
        own.parent.mkdir(parents=True)
        own.write_text('#!/bin/sh\n')
        if not win:  # there every file can be run
            self.assertIsNone(self.sb.own_python(self.home), 'a file that cannot be run is not a Python')
        own.chmod(0o755)
        self.sb.install(home=self.home)
        s = json.loads(self.settings.read_text())
        self.assertEqual(s['statusLine']['command'], self.sb._fast_cmd(own.as_posix(), f"{home}/.claude/switchboard/sb.py", "statusline"))
        for ev in ('UserPromptSubmit', 'SessionStart', 'SessionEnd'):
            cmds = [h['command'] for g in s['hooks'][ev] for h in g['hooks'] if 'sb.py' in h['command']]
            self.assertEqual(cmds, [self.sb._hook_cmd(own.as_posix(), f'{home}/.claude/switchboard/sb.py', 'hook')], ev)
        mcp = json.loads((self.home / '.claude.json').read_text())['mcpServers']['switchboard']
        self.assertEqual(mcp['command'], own.as_posix())
        # and uninstall still knows its own hooks when they are written that way
        self.sb.uninstall(home=self.home)
        s = json.loads(self.settings.read_text())
        self.assertFalse(any('sb.py' in h['command'] for gs in s.get('hooks', {}).values() for g in gs for h in g['hooks']))
        self.assertEqual(s['statusLine']['command'], 'printf old')

    def test_a_home_folder_with_a_space_quotes_the_python_too(self):
        s = self.sb.merge_settings({}, '/Users/Example User/.claude/switchboard/sb.py', '/Users/Example User/.local/share/switchboard/python/bin/python3')
        cmd = s['hooks']['SessionStart'][0]['hooks'][0]['command']
        self.assertTrue(cmd.endswith(' "/Users/Example User/.claude/switchboard/sb.py" hook'), cmd)
        self.assertIn('"/Users/Example User/.local/share/switchboard/python/bin/python3" ', cmd)
        self.assertTrue(self.sb._sb_hook(cmd))

    def test_a_windows_python_with_a_space_starts_in_powershell_too(self):
        with mock.patch.object(self.sb, 'IS_WIN', True):
            exe, f = 'C:/Users/Example User/python/python.exe', 'C:\\Users\\Example User\\sb.py'
            want = 'C:/"Users/Example User/python/python.exe" '
            for path in (exe, exe.replace('/', '\\')):
                self.assertTrue(self.sb._hook_cmd(path, f, 'hook').startswith(want + '-I -c "import sys'))
                self.assertEqual(self.sb._cmd(path, f, 'statusline'), want + '"C:/Users/Example User/sb.py" statusline')
            self.assertTrue(self.sb._sb_hook(self.sb._hook_cmd(exe, f, 'hook')))
            self.assertTrue(self.sb._hook_cmd(exe, f, 'codex-hook').startswith(f'"{exe}" -c "import sys'))
            self.assertEqual(self.sb._cmd('python', 'C:/sb.py', 'hook'), 'python C:/sb.py hook')

    def test_a_hook_whose_file_is_gone_lets_the_message_through(self):
        d, chat = Path(self.tmp) / 'a folder', Path(self.tmp) / 'chat'
        d.mkdir(), chat.mkdir()
        for name in ('os', 'runpy', 'json'):  # what lies in the chat's folder is never run
            (chat / f'{name}.py').write_text('raise SystemExit(9)\n')
        f = d / 'sb.py'
        exe = Path(sys.executable).as_posix()
        shells = [lambda c, **kw: subprocess.run(c, shell=True, **kw)]
        if os.name == 'nt':  # Claude Code takes Git Bash or PowerShell there, and Codex cmd
            if shutil.which('powershell'):
                shells.append(lambda c, **kw: subprocess.run(['powershell', '-Command', c], **kw))
            from tests.helpers import run_installer_bash
            shells.append(run_installer_bash)
        for win in (False, True) if os.name != 'nt' else (True,):
            with mock.patch.object(self.sb, 'IS_WIN', win):
                cmds = {v: self.sb._hook_cmd(exe, str(f), v) for v in ('hook', 'hook-ask', 'codex-hook')}
            for index, shell in enumerate(shells):
                with self.subTest(shell=index, windows=win):
                    for verb, cmd in cmds.items():
                        if verb == 'codex-hook' and index and os.name == 'nt':
                            continue  # Codex uses cmd
                        def run():
                            return shell(cmd, cwd=chat, input='said', capture_output=True, text=True, timeout=60)
                        f.unlink(missing_ok=True)
                        r = run()
                        self.assertEqual((r.returncode, r.stdout, r.stderr), (0, '', ''), cmd)
                        f.write_text('import json, os, sys\nif __name__ == "__main__":\n    print(sys.argv[1:], os.path.basename(__file__), sys.stdin.read())\n    sys.exit(3)\n')
                        r = run()
                        self.assertEqual((r.stdout.strip(), r.returncode if shell is shells[0] else 3), (f"['{verb}'] sb.py said", 3), (cmd, r.stderr))

    def test_an_update_writes_the_new_hooks_once_and_uninstall_knows_both(self):
        self.sb.install(home=self.home)
        s = json.loads(self.settings.read_text())
        new = s['hooks']['Stop'][0]['hooks'][0]['command']
        old = 'python3 /h/.claude/switchboard/sb.py hook'
        s['hooks']['Stop'][0]['hooks'][0]['command'] = old
        self.settings.write_text(json.dumps(s))
        self.sb.install(home=self.home)
        first = self.settings.read_text()
        self.assertEqual([h['command'] for g in json.loads(first)['hooks']['Stop'] for h in g['hooks']], [new])
        self.sb.install(home=self.home)
        self.assertEqual(self.settings.read_text(), first)
        self.assertTrue(self.sb._is_sb_codex_hook(new.replace(' hook', ' codex-hook')) and self.sb._is_sb_codex_hook('python3 /h/sb.py codex-hook'))
        for cmd in (new, old):
            s['hooks']['Stop'][0]['hooks'][0]['command'] = cmd
            self.settings.write_text(json.dumps(s))
            self.sb.uninstall(home=self.home)
            self.assertNotIn('sb.py', self.settings.read_text())

    def test_dry_run_changes_nothing(self):
        before = self.settings.read_text()
        self.sb.install(dry_run=True, home=self.home)
        self.assertEqual(self.settings.read_text(), before)
        self.assertFalse((self.home / '.claude' / 'agents').exists())

    def test_uninstall_on_windows_removes_the_launcher_task(self):
        from unittest import mock
        ran = []
        with mock.patch.object(self.sb, 'IS_WIN', True), \
                mock.patch.object(self.sb.subprocess, 'run', lambda cmd, **k: ran.append(cmd)):
            self.sb.uninstall(home=self.home)
        self.assertIn(['schtasks', '/delete', '/tn', 'SwitchboardLaunch', '/f'], ran)

    def test_uninstall_restores_statusline_and_removes_hooks(self):
        sb_options(self.sb, **SETUP_ON)
        self.sb.install(home=self.home); self.sb.uninstall(home=self.home)
        s = json.loads(self.settings.read_text())
        self.assertEqual(s['statusLine']['command'], 'printf old')
        self.assertNotIn('CLAUDE_CODE_AUTO_COMPACT_WINDOW', s['env'])
        self.assertFalse(any('sb.py' in h['command'] for g in s['hooks'].get('SessionStart', []) for h in g['hooks']))
        self.assertEqual((self.home / '.claude' / 'CLAUDE.md').read_text(), '# Global\n')
        self.assertFalse((self.home / '.claude' / 'agents' / 'Explore.md').exists())


class SetupOptionsTest(unittest.TestCase):
    """The three changes to the user's own Claude setup are opt-in, and turning one off takes back only what
    Switchboard added."""
    def setUp(self):
        self.tmp = tempfile.mkdtemp(); self.sb = fresh_sb(self.tmp)
        self.home = Path(self.tmp) / 'home'; self.cdir = self.home / '.claude'; self.cdir.mkdir(parents=True)
        self.settings, self.cm, self.ex = self.cdir / 'settings.json', self.cdir / 'CLAUDE.md', self.cdir / 'agents' / 'Explore.md'
        self.settings.write_text(json.dumps({'env': {'KEEP': '1'}}))
        self.cm.write_text('# Global\n\n- Be brief.\n')

    def env(self):
        return json.loads(self.settings.read_text()).get('env') or {}

    def test_a_new_install_changes_nothing_of_the_users(self):
        self.sb.install(home=self.home)  # before the first poll
        sb_options(self.sb)  # the poll: all off
        self.sb.install(home=self.home)
        self.assertEqual(self.cm.read_text(), '# Global\n\n- Be brief.\n')
        self.assertFalse(self.ex.exists())
        self.assertEqual(self.env(), {'KEEP': '1'})

    def test_on_adds_each_and_off_takes_back_only_those(self):
        sb_options(self.sb, **SETUP_ON)
        self.sb.install(home=self.home)
        self.assertIn(self.sb.CLAUDE_MD_OPEN + '\n' + self.sb.CLAUDE_MD_RULE + '\n' + self.sb.CLAUDE_MD_CLOSE, self.cm.read_text())
        self.assertEqual(self.ex.read_text(), self.sb.EXPLORE_MD)
        self.assertEqual(self.env()['CLAUDE_CODE_AUTO_COMPACT_WINDOW'], '300000')
        self.cm.write_text(self.cm.read_text() + '\n- Added later by the user.\n')
        done = self.sb.apply_setup(self.cdir, {})
        self.assertEqual(set(done.values()), {'removed'})
        self.assertEqual(self.cm.read_text(), '# Global\n\n- Be brief.\n\n- Added later by the user.\n')
        self.assertFalse(self.ex.exists())
        self.assertEqual(self.env(), {'KEEP': '1'})
        self.assertEqual(self.sb.apply_setup(self.cdir, {}), {}, 'nothing left to take back')

    def test_what_the_user_wrote_is_never_replaced_or_removed(self):
        self.ex.parent.mkdir()
        self.ex.write_text('---\nname: Explore\nmodel: haiku\n---\nMine.\n')
        self.cm.write_text('- Subagent models: my own rule.\n')
        self.settings.write_text(json.dumps({'env': {'CLAUDE_CODE_AUTO_COMPACT_WINDOW': '500000'}}))
        self.sb.install(home=self.home)
        on = dict(SETUP_ON)
        self.assertEqual(self.sb.apply_setup(self.cdir, on), {})
        self.assertEqual(self.sb.apply_setup(self.cdir, {}), {})
        self.assertEqual(self.ex.read_text(), '---\nname: Explore\nmodel: haiku\n---\nMine.\n')
        self.assertEqual(self.cm.read_text(), '- Subagent models: my own rule.\n')
        self.assertEqual(self.env()['CLAUDE_CODE_AUTO_COMPACT_WINDOW'], '500000')
        self.sb.uninstall(home=self.home)
        self.assertTrue(self.ex.exists())
        self.assertEqual(self.cm.read_text(), '- Subagent models: my own rule.\n')

    def test_an_older_install_counts_what_it_wrote_as_its_own(self):
        # before setup.json: install added all three unasked, the rule as a bare line
        hook = {'type': 'command', 'command': 'python3 /h/.claude/switchboard/sb.py hook'}
        self.settings.write_text(json.dumps({'env': {'CLAUDE_CODE_AUTO_COMPACT_WINDOW': '300000'},
                                             'hooks': {'Stop': [{'hooks': [hook]}]}}))
        self.cm.write_text('# Global\n\n' + self.sb.CLAUDE_MD_RULE + '\n')
        self.ex.parent.mkdir(); self.ex.write_text(self.sb.EXPLORE_MD)
        self.sb.install(home=self.home)  # the upgrade, before the server has said: everything stays
        self.assertEqual(self.ex.read_text(), self.sb.EXPLORE_MD)
        self.assertIn(self.sb.CLAUDE_MD_RULE, self.cm.read_text())
        self.assertEqual(self.env()['CLAUDE_CODE_AUTO_COMPACT_WINDOW'], '300000')
        self.assertEqual(self.sb.apply_setup(self.cdir, SETUP_ON), {}, 'the migrated server keeps them on: no change')
        self.assertEqual(self.sb.apply_setup(self.cdir, {}), {k: 'removed' for k in SETUP_ON})
        self.assertEqual(self.cm.read_text(), '# Global\n')
        self.assertFalse(self.ex.exists())
        self.assertNotIn('CLAUDE_CODE_AUTO_COMPACT_WINDOW', self.env())

    def test_the_poll_applies_a_change_only_to_the_installed_setup(self):
        sb_options(self.sb, **SETUP_ON)  # SB_HOME is not inside this Claude folder: nothing is touched
        self.assertFalse(self.ex.exists())
        import os
        os.environ['SB_HOME'] = str(self.cdir / 'switchboard'); os.environ['SB_CLAUDE_DIR'] = str(self.cdir)
        try:
            sb = fresh_sb.__globals__['importlib'].reload(self.sb)
            sb_options(sb, setup_explore_agent=True)
            self.assertEqual(self.ex.read_text(), sb.EXPLORE_MD)
            sb_options(sb, setup_explore_agent=True)  # the same again: no work
            sb_options(sb)
            self.assertFalse(self.ex.exists())
        finally:
            os.environ.pop('SB_CLAUDE_DIR', None)


class KeepTheUsersFilesTest(unittest.TestCase):
    """#306: turning the rule off, updating or uninstalling takes out only what Switchboard wrote."""
    def setUp(self):
        self.tmp = tempfile.mkdtemp(); self.sb = fresh_sb(self.tmp)
        self.home = Path(self.tmp) / 'home'; self.cdir = self.home / '.claude'; self.cdir.mkdir(parents=True)
        self.settings, self.cm = self.cdir / 'settings.json', self.cdir / 'CLAUDE.md'
        self.settings.write_text('{}')
        self.block = f'{self.sb.CLAUDE_MD_OPEN}\n{self.sb.CLAUDE_MD_RULE}\n{self.sb.CLAUDE_MD_CLOSE}\n'

    def rule_on(self, text):
        self.cm.write_bytes(text.encode() if isinstance(text, str) else text)
        self.sb.install(home=self.home)
        self.assertEqual(self.sb.apply_setup(self.cdir, {'setup_subagent_rule': True}), {'setup_subagent_rule': 'added'})

    def both_ways(self, change, want):
        """Install, let the user change CLAUDE.md, then turn the setting off and (from the start again) uninstall."""
        for off in (lambda: self.sb.apply_setup(self.cdir, {}), lambda: self.sb.uninstall(home=self.home)):
            self.rule_on('# Mine\n')
            self.cm.write_bytes(change(self.cm.read_text()).encode())
            off()
            self.assertEqual(self.cm.read_bytes().decode(), want)

    def test_a_missing_or_changed_closing_comment_takes_nothing_else(self):
        rest = '\n# Later\n\n- One.\n\n\n\n- Two.\n'
        self.both_ways(lambda t: t.replace(self.sb.CLAUDE_MD_CLOSE + '\n', '') + rest, '# Mine\n' + rest)
        for close in (self.sb.CLAUDE_MD_CLOSE + ' ', '<!-- / switchboard -->'):
            self.both_ways(lambda t: t.replace(self.sb.CLAUDE_MD_CLOSE, close) + rest, '# Mine\n\n' + close + '\n' + rest)

    def test_lines_the_user_put_inside_the_block_stay(self):
        self.both_ways(lambda t: t.replace(self.sb.CLAUDE_MD_CLOSE, '- Mine, inside.\n' + self.sb.CLAUDE_MD_CLOSE),
                       '# Mine\n\n- Mine, inside.\n')
        self.both_ways(lambda t: t.replace('"haiku"', '"sonnet"'),
                       '# Mine\n\n' + self.sb.CLAUDE_MD_RULE.replace('"haiku"', '"sonnet"') + '\n')

    def test_a_moved_block_leaves_the_blank_line_between_the_users_lines(self):
        self.both_ways(lambda t: 'One\n\n' + self.block + 'Two\n', 'One\n\nTwo\n')

    def test_the_users_own_bytes_come_back_exactly(self):
        for raw in (b'# A\n\n\n\n- b  \n\n\n', b'# A\r\n- b\n- c\r\n', b'\n\n# A \xff\xfe\n', b'', b'\n \n'):
            for off in (lambda: self.sb.apply_setup(self.cdir, {}), lambda: self.sb.uninstall(home=self.home)):
                self.rule_on(raw)
                self.assertTrue(self.cm.read_bytes().startswith(raw), 'adding the rule only adds')
                off()
                self.assertEqual(self.cm.read_bytes(), raw)

    def test_an_older_bare_rule_twice_is_left_alone(self):
        text = f'{self.sb.CLAUDE_MD_RULE}\n# Mine\n{self.sb.CLAUDE_MD_RULE}\n'
        self.assertEqual(self.sb._strip_rule(text), text)

    def test_a_file_that_changes_meanwhile_keeps_the_change(self):
        self.rule_on('# Mine\n')
        real, n = self.sb._backup, []

        def backup(p):
            real(p)
            if Path(p) == self.cm and not n:
                n.append(1)
                self.cm.write_text(self.cm.read_text() + '- Just now.\n')
        self.sb._backup = backup
        self.sb.apply_setup(self.cdir, {})
        self.assertEqual(self.cm.read_text(), '# Mine\n\n- Just now.\n')

    def test_uninstall_copies_claude_md_first(self):
        self.rule_on('# Mine\n')
        for b in self.cdir.glob('CLAUDE.md.bak-sb-*'):
            b.unlink()
        before = self.cm.read_bytes()
        self.sb.uninstall(home=self.home)
        self.assertEqual([b.read_bytes() for b in self.cdir.glob('CLAUDE.md.bak-sb-*')], [before])

    def test_a_second_uninstall_takes_nothing(self):
        self.sb.install(home=self.home)
        self.sb.uninstall(home=self.home)
        self.cm.write_text('# Mine\n\n' + self.sb.CLAUDE_MD_RULE + '\n')
        self.settings.write_text(json.dumps({'env': {self.sb.COMPACT_KEY: self.sb.COMPACT_WINDOW}}))
        self.sb.uninstall(home=self.home)
        self.assertEqual(self.cm.read_text(), '# Mine\n\n' + self.sb.CLAUDE_MD_RULE + '\n')
        self.assertEqual(json.loads(self.settings.read_text())['env'], {self.sb.COMPACT_KEY: self.sb.COMPACT_WINDOW})

    def line(self, cmd=None):
        s = json.loads(self.settings.read_text())
        if cmd is None:
            return (s.get('statusLine') or {}).get('command')
        s['statusLine'] = {'type': 'command', 'command': cmd}
        self.settings.write_text(json.dumps(s))

    def test_the_old_status_line_goes_back_only_over_switchboards(self):
        prev = self.cdir / 'switchboard' / 'statusline.prev.json'
        self.line('printf old')
        self.sb.install(home=self.home)
        for own in ('printf new', 'python3 ~/bin/mysb.py statusline', f'python3 {self.cdir}/switchboard/sb.py statusline | tr a b'):
            self.line(own)
            self.sb.uninstall(home=self.home)
            self.assertEqual(self.line(), own)
            self.assertFalse(prev.exists())
            self.sb.install(home=self.home)  # the next install keeps the one there now
            self.sb.uninstall(home=self.home)
            self.assertEqual(self.line(), own)
            self.assertFalse(prev.exists(), 'put back, so no longer kept')
            self.sb.install(home=self.home)

    def test_an_update_keeps_the_status_line_the_user_chose_last(self):
        self.line('printf old')
        self.sb.install(home=self.home)
        self.line('printf new')
        self.sb.install(home=self.home)
        self.sb.install(home=self.home)
        self.sb.uninstall(home=self.home)
        self.assertEqual(self.line(), 'printf new')

    def test_a_status_line_the_user_took_out_does_not_come_back(self):
        for again in (False, True):
            self.line('printf old')
            self.sb.install(home=self.home)
            s = json.loads(self.settings.read_text())
            s.pop('statusLine')
            self.settings.write_text(json.dumps(s))
            if again:
                self.sb.install(home=self.home)
            self.sb.uninstall(home=self.home)
            self.assertIsNone(self.line())

    def test_a_hook_the_user_added_to_switchboards_group_stays(self):
        self.sb.install(home=self.home)
        s = json.loads(self.settings.read_text())
        mine = [{'type': 'command', 'command': c} for c in ('printf mine', 'python3 ~/bin/mysb.py hook')]
        group = s['hooks']['Stop'][0]
        group['matcher'] = 'x'
        group['hooks'] = [mine[0], *group['hooks'], mine[1]]
        self.settings.write_text(json.dumps(s))
        for _ in range(2):  # an update, and one more
            self.sb.install(home=self.home)
            stop = json.loads(self.settings.read_text())['hooks']['Stop']
            self.assertEqual(stop[0], {'matcher': 'x', 'hooks': mine})
            self.assertEqual([self.sb._sb_hook(h['command']) for g in stop[1:] for h in g['hooks']], [True])
        s = json.loads(self.settings.read_text())
        s['hooks']['Stop'][1]['hooks'].append(mine[0])
        self.settings.write_text(json.dumps(s))
        self.sb.uninstall(home=self.home)
        self.assertEqual(json.loads(self.settings.read_text())['hooks'],
                         {'Stop': [{'matcher': 'x', 'hooks': mine}, {'hooks': [mine[0]]}]})


class BrandingTest(unittest.TestCase):
    def test_the_launcher_label_matches_branding(self):
        # sb.py is copied to each machine on its own, so it cannot read branding.toml: the two must be kept equal.
        text = (Path(__file__).resolve().parents[1] / 'branding.toml').read_text()
        m = re.search(r'^launcher_id\s*=\s*"([^"]+)"', text, re.M)
        self.assertIsNotNone(m, 'branding.toml has no launcher_id')
        sb = fresh_sb(tempfile.mkdtemp())
        self.assertEqual(sb.LAUNCHER_LABEL, m.group(1))


class ClaudeFilesTest(unittest.TestCase):
    """~/.claude.json and settings.json are Claude Code's: Switchboard's changes keep the file's permissions, a
    symlinked file stays a symlink, and a change Claude Code made in between is never undone."""

    def setUp(self):
        import os
        self.os = os
        self.tmp = Path(tempfile.mkdtemp()).resolve()
        self.cj = self.tmp / 'claude.json'
        os.environ['SB_CLAUDE_JSON'] = str(self.cj)
        self.addCleanup(os.environ.pop, 'SB_CLAUDE_JSON', None)
        self.sb = fresh_sb(self.tmp)
        self.home = self.tmp / 'home'
        (self.home / '.claude').mkdir(parents=True)
        self.settings = self.home / '.claude' / 'settings.json'
        self.proj = self.tmp / 'proj'
        self.proj.mkdir()

    def mode(self, p):
        return self.os.stat(p).st_mode & 0o777

    @unittest.skipIf(__import__('os').name == 'nt', 'POSIX permissions')
    def test_the_file_keeps_its_permissions(self):
        self.cj.write_text(json.dumps({'oauthAccount': {'token': 'x'}}))
        self.os.chmod(self.cj, 0o600)
        self.assertTrue(self.sb.pretrust(self.proj))
        self.assertEqual(self.mode(self.cj), 0o600)
        self.settings.write_text('{}')
        self.os.chmod(self.settings, 0o640)
        self.sb.install(home=self.home)
        self.assertEqual(self.mode(self.settings), 0o640)
        self.assertEqual(self.mode(self.home / '.claude.json'), 0o600, 'a file Switchboard makes is the user\'s alone')

    def test_a_symlinked_file_stays_a_symlink(self):
        from tests.helpers import fixture_symlink
        dot = self.tmp / 'dotfiles'
        dot.mkdir()
        (dot / 'settings.json').write_text(json.dumps({'model': 'opus'}))
        fixture_symlink(dot / 'settings.json', self.settings)
        (dot / 'claude.json').write_text('{}')
        fixture_symlink(dot / 'claude.json', self.cj)
        self.sb.install(home=self.home)
        self.sb.pretrust(self.proj)
        self.assertTrue(self.settings.is_symlink())
        self.assertTrue(self.cj.is_symlink())
        s = json.loads((dot / 'settings.json').read_text())
        self.assertEqual(s['model'], 'opus')
        self.assertIn('UserPromptSubmit', s['hooks'])
        self.assertTrue(json.loads((dot / 'claude.json').read_text())['projects'][self.sb.trust_key(self.proj)]['hasTrustDialogAccepted'])
        self.sb.uninstall(home=self.home)
        self.assertTrue(self.settings.is_symlink())
        self.assertEqual(json.loads((dot / 'settings.json').read_text()), {'model': 'opus', 'hooks': {}})

    def test_what_claude_code_wrote_meanwhile_is_kept(self):
        self.cj.write_text(json.dumps({'numStartups': 1}))
        real, wrote = self.sb._backup, []

        def backup(p):  # between Switchboard's read and its write, Claude Code saves the file
            if not wrote:
                wrote.append(1)
                self.cj.write_text(json.dumps({'numStartups': 2, 'projects': {'/elsewhere': {'hasTrustDialogAccepted': True}}}))
            real(p)
        self.sb._backup = backup
        self.assertTrue(self.sb.pretrust(self.proj))
        d = json.loads(self.cj.read_text())
        self.assertEqual(d['numStartups'], 2)
        self.assertEqual(set(d['projects']), {'/elsewhere', self.sb.trust_key(self.proj)})

    def test_a_file_that_never_stops_changing_is_left_alone_with_a_clear_word(self):
        self.cj.write_text('{}')
        n = [0]

        def backup(p):
            n[0] += 1
            self.cj.write_text(json.dumps({'n': n[0]}))
        self.sb._backup = backup
        with self.assertRaises(self.sb.CfgChanged) as e:
            self.sb.grant_trust(self.proj)
        self.assertIn('Try again', str(e.exception))
        self.assertIsInstance(e.exception, OSError)
        self.assertEqual(json.loads(self.cj.read_text()), {'n': n[0]})
        self.assertEqual([f.name for f in self.tmp.glob('claude.json.*tmp')], [])

    def test_only_the_newest_backups_are_kept_and_they_are_private(self):
        self.cj.write_text('{}')
        self.os.chmod(self.cj, 0o644)
        old = [self.tmp / f'claude.json.bak-sb-202601{d:02d}-101010' for d in range(1, 9)]
        for b in old:
            b.write_text('{"old": true}')
        once = self.tmp / 'claude.json.bak-sb-computer-use'
        once.write_text('{}')
        self.sb.pretrust(self.proj)
        left = sorted(b.name for b in self.tmp.glob('claude.json.bak-sb-2*'))
        self.assertEqual(len(left), 3)
        self.assertEqual(left[:2], [old[-2].name, old[-1].name])
        self.assertTrue(once.exists(), 'the one copy from before computer use is not a dated backup')
        if self.os.name != 'nt':
            for b in self.tmp.glob('claude.json.bak-sb-2*'):
                self.assertEqual(self.mode(b), 0o600)
