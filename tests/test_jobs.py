import json, os, plistlib, re, tempfile, time, unittest
from pathlib import Path
from unittest import mock
if not (Path(__file__).resolve().parents[1] / 'agent' / 'sb.py').is_file():
    raise unittest.SkipTest('Helper source is missing')
from tests.test_rpc import RpcBase, NOW, SID_A, SID_B
from tests.helpers import write_transcript, user, assistant


class JobBase(RpcBase):
    def setUp(self):
        super().setUp()
        self.triggered = []
        self.sb.trigger_launcher = lambda: self.triggered.append(1)
        self.launched = []

        def no_claude(*a, **kw):  # titles fall back to the message's first words; never a real claude -p here
            raise RuntimeError('no claude in tests')
        self.sb.run_claude_opus = no_claude

    def runner(self, rc=0, out='  claude stop 3022c163    stop this session\n'):
        def run(argv, cwd, env):
            self.launched.append({'argv': argv, 'cwd': cwd, 'env': env})
            return rc, out
        return run

    def job(self, req):
        r = self.sb.rpc(req, NOW, agents=[])
        self.assertTrue(r['ok'], r)
        return r['job']

    def drain(self, **kw):
        self.sb.launch_queue(runner=kw.get('runner') or self.runner(), find_url=kw.get('find_url') or (lambda bg: 'https://claude.ai/code/session_X'),
                             make_handoff=kw.get('make_handoff') or (lambda tp, sid: self.sb.handoff_path(sid).write_text('HANDOFF ' + sid)),
                             now=NOW + 5, live=kw.get('live') or (lambda bg: 'ready'))


class LaunchArgvTest(JobBase):
    def test_queued_message_requires_positive_idle_at_launch(self):
        for status in (None, 'stopped', 'waiting', 'busy'):
            with self.assertRaises(self.sb.RpcError):
                self.sb.message_ok({'status': status}, False, True)
        self.sb.message_ok({'status': 'idle'}, False, True)

    def test_start_argv_is_a_list_with_marker_prompt(self):
        argv = self.sb.launch_argv({'name': 'My task', 'model': 'sonnet', 'prompt': '-rf "quoted"; rm x', 'id': 'j1'}, exe='claude')
        self.assertEqual(argv[:4], ['claude', '--bg', '--remote-control', '--name'])
        self.assertIn('My task', argv)
        self.assertEqual(argv[argv.index('--model') + 1], 'sonnet')
        self.assertEqual(argv[-1], ' -rf "quoted"; rm x')   # leading dash cannot become a flag

    def test_resume_argv(self):
        argv = self.sb.launch_argv({'name': 'x', 'resume': SID_A, 'id': 'j1'}, exe='claude')
        self.assertEqual(argv[argv.index('--resume') + 1], SID_A)

    def test_parse_bg_id(self):
        self.assertEqual(self.sb.parse_bg_id('\x1b[2m  claude logs 03bf7f41  show\n  claude stop 03bf7f41'), '03bf7f41')
        self.assertIsNone(self.sb.parse_bg_id('Workspace not trusted.'))
        # resuming a chat that runs already: Claude names the original first, then the copy it started
        note = ('note: session 76b2f223 is already running in the background, so this started a copy as 68cd24c4. '
                '`claude attach 76b2f223` opens the original.\n  claude attach 68cd24c4  open it\n')
        self.assertEqual(self.sb.parse_bg_id(note), '68cd24c4')


class StartJobTest(JobBase):
    def test_start_queues_triggers_and_launches(self):
        jid = self.job({'verb': 'start', 'folder': 'proj', 'prompt': 'hello', 'model': 'haiku'})
        self.assertEqual(self.triggered, [1])
        self.assertEqual(self.sb.rpc({'verb': 'job', 'id': jid}, NOW, agents=[])['state'], 'queued')
        self.drain()
        r = self.sb.rpc({'verb': 'job', 'id': jid}, NOW + 6, agents=[])
        self.assertEqual(r['state'], 'done')
        self.assertEqual(r['bg_id'], '3022c163')
        self.assertEqual(r['url'], 'https://claude.ai/code/session_X')
        l = self.launched[0]
        self.assertEqual(Path(l['cwd']), (self.root / 'proj').resolve())
        self.assertNotIn('SB_INTERNAL', l['env'])
        self.assertNotIn('ANTHROPIC_API_KEY', l['env'])
        self.assertEqual(l['argv'][-1], 'hello')

    def test_a_failed_start_does_not_take_another_receipt(self):
        prompts = ['first', 'second', 'third']
        jobs = [self.job(dict(verb='start', folder='proj', prompt=text)) for text in prompts]
        seen = []
        def launch(argv, cwd, env):
            text = argv[-1]
            seen.append(text)
            if text == 'second':
                raise TimeoutError('missing answer')
            return 0, '  claude stop %08x    stop this session\n' % (100 + prompts.index(text))
        with mock.patch.object(self.sb, 'JOBS_PARALLEL', 1):
            self.drain(runner=launch)
        self.assertCountEqual(seen, prompts)
        results = [self.sb.rpc(dict(verb='job', id=jid), NOW + 6, agents=[]) for jid in jobs]
        self.assertEqual([r['state'] for r in results], ['done', 'error', 'done'])
        self.assertEqual([results[i]['bg_id'] for i in (0, 2)], ['00000064', '00000066'])

    def test_start_rejects_bad_input(self):
        for req in [{'verb': 'start', 'folder': '../x'}, {'verb': 'start', 'folder': 'nope'},
                    {'verb': 'start', 'folder': 'proj', 'model': 'gpt'}, {'verb': 'start', 'folder': 'proj', 'name': 'a\nb'}]:
            self.assertFalse(self.sb.rpc(req, NOW, agents=[])['ok'], req)
        self.assertEqual(self.triggered, [])

    def test_start_at_root_allowed(self):
        self.assertTrue(self.sb.rpc({'verb': 'start', 'folder': ''}, NOW, agents=[])['ok'])
        with mock.patch.object(self.sb, 'machine_name', lambda: 'laptop'):
            self.assertTrue(self.sb.rpc({'verb': 'start', 'folder': ''}, NOW, agents=[])['ok'])

    def test_background_disclaimer_leaves_consent_to_the_user(self):
        refused = '--bg with bypassPermissions requires accepting the disclaimer first'
        if os.name == 'nt':
            fake = self.tmp / 'claude.cmd'
            fake.write_bytes(f'@echo off\r\n>>calls echo %*\r\n>&2 echo {refused}\r\nexit /b 1\r\n'.encode())
        else:
            fake = self.tmp / 'claude'
            fake.write_text(f"""#!/bin/sh
echo "$@" >> calls
echo '{refused}' >&2
exit 1
""")
            fake.chmod(0o700)
        settings = self.cdir / 'settings.json'
        before = settings.read_bytes() if settings.exists() else None
        with mock.patch.object(self.sb, '_claude_exe', return_value=str(fake)), \
                mock.patch.object(self.sb, 'claude_flags', return_value=['--permission-mode']), \
                mock.patch.object(self.sb, 'claude_perms', return_value=['manual', 'bypassPermissions']), \
                mock.patch.object(self.sb, 'scoped_launch', side_effect=lambda kind, argv: argv):
            for mode, advice in [('bypassPermissions', 'claude --dangerously-skip-permissions'), (None, 'Asks first')]:
                flags = [['--permission-mode', mode]] if mode else []
                jid = self.job({'verb': 'start', 'folder': 'proj', 'flags': flags, 'prompt': 'keep this'})
                self.drain(runner=self.sb._run_launch)
                result = self.sb.rpc({'verb': 'job', 'id': jid}, NOW + 6, agents=[])
                self.assertEqual(result['state'], 'error')
                self.assertIn(advice, result['error'])
                self.assertTrue(result['unstarted'])
        calls = (self.root / 'proj' / 'calls').read_text().splitlines()
        self.assertEqual(len(calls), 2)
        self.assertIn('--permission-mode=bypassPermissions', calls[0])
        self.assertNotIn('--permission-mode', calls[1])
        self.assertTrue(all('--bg' in c and 'keep this' in c for c in calls))
        self.assertEqual(settings.read_bytes() if settings.exists() else None, before)

    def test_slow_disclaimer_is_still_a_definite_refusal(self):
        jid = self.job({'verb': 'start', 'folder': 'proj', 'prompt': 'keep this'})
        with mock.patch.object(self.sb, 'CARRY_RETRY_S', 0):
            self.drain(runner=self.runner(1, '--bg with bypassPermissions requires accepting the disclaimer first'))
        self.assertTrue(self.sb.rpc({'verb': 'job', 'id': jid}, NOW + 6, agents=[])['unstarted'])

    def test_first_launch_guidance(self):
        for reason, action in [('Please run /login', 'Accounts'), ('Finish onboarding', 'run `claude`'),
                               ('Choose a theme', 'run `claude`')]:
            self.assertIn(action, self.sb.claude_setup_error(reason.lower(), []))

    def test_disclaimer_when_user_settings_are_disabled(self):
        reason = ('--bg with bypassPermissions requires accepting the disclaimer first. '
                  'Acceptance is kept in your user settings, which this launch does not read.')
        self.assertIn('read your user settings', self.sb.claude_setup_error(reason.lower(), []))

    def test_launch_failure_is_readable(self):
        jid = self.job({'verb': 'start', 'folder': 'proj'})
        self.drain(runner=self.runner(rc=1, out='\x1b[31mWorkspace not trusted.\x1b[0m The home directory...'))
        r = self.sb.rpc({'verb': 'job', 'id': jid}, NOW + 6, agents=[])
        self.assertEqual(r['state'], 'error')
        self.assertIn('Workspace not trusted', r['error'])
        self.assertNotIn('\x1b', r['error'])

    def test_a_failed_job_says_whether_claude_can_have_started(self):
        def slow(argv, cwd, env):
            raise TimeoutError('no answer in time')

        dead, boom = (lambda bg: 'dead'), mock.Mock(side_effect=self.sb.RpcError('It could not be ended.'))
        for name, kw, end, unstarted in (
                ('refused at once', {'runner': self.runner(rc=1, out='bad flag')}, None, True),
                ('no answer', {'runner': slow}, None, False),
                ('said yes, but named no chat', {'runner': self.runner(rc=0, out='hm')}, None, False),
                ('never came up', {'live': dead}, None, False),
                ('stuck, and not ended', {'live': dead}, boom, False)):
            with self.subTest(name), mock.patch.object(self.sb, 'end_bg', end or (lambda bg: None)):
                jid = self.job({'verb': 'start', 'folder': 'proj', 'prompt': 'hello'})
                self.drain(**kw)
                r = self.sb.rpc({'verb': 'job', 'id': jid}, NOW + 6, agents=[])
                self.assertEqual((r['state'], r.get('unstarted') is True), ('error', unstarted), r)
        # a second try that is refused says nothing about the first one, which had started a chat
        tries = [(0, '  claude stop 3022c163  x'), (1, 'bad flag')]
        with mock.patch.object(self.sb, 'end_bg', lambda bg: None):
            jid = self.job({'verb': 'start', 'folder': 'proj', 'prompt': 'hello'})
            self.drain(runner=lambda *a: tries.pop(0), live=dead)
        r = self.sb.rpc({'verb': 'job', 'id': jid}, NOW + 6, agents=[])
        self.assertEqual((r['state'], tries, r.get('unstarted') is True), ('error', [], False), r)

    def test_result_retry_does_not_launch_again(self):
        jid = self.job({'verb': 'start', 'folder': 'proj', 'prompt': 'hello'})
        save, tries = self.sb._jput, []

        def flaky(p, row, *args, **kw):
            if p.name == jid + '.result.json' and row.get('state') == 'done':
                tries.append(row)
                if len(tries) == 1:
                    raise OSError('busy')
            return save(p, row, *args, **kw)
        with mock.patch.object(self.sb, '_jput', flaky):
            self.drain()
        self.assertEqual((len(tries), len(self.launched)), (2, 1))

    def test_late_result_requires_both_chat_ids(self):
        jid = 'a' * 12
        self.sb._jput(self.sb.paths_q()['queue'] / (jid + '.result.json'),
                      dict(state='running', started=NOW - 9999, sid=SID_A, bg_id='3022c163'))
        for sid, expected in ((SID_A, 'done'), ('other', 'error')):
            with mock.patch.object(self.sb, 'bg_session_id', return_value=sid):
                self.assertEqual(self.sb.rpc({'verb': 'job', 'id': jid}, NOW, agents=[])['state'], expected)

    def test_worker_start_failure_answers_the_job(self):
        jid = self.job({'verb': 'start', 'folder': 'proj', 'prompt': 'hello'})
        with mock.patch.object(self.sb.threading.Thread, 'start', side_effect=RuntimeError('no worker')):
            self.drain()
        result = self.sb.rpc({'verb': 'job', 'id': jid}, NOW + 6, agents=[])
        self.assertEqual((result['state'], result.get('unstarted')), ('error', True))
        self.assertEqual(self.launched, [])

    def test_a_job_that_never_ran_says_that_claude_never_started(self):
        q = self.sb.paths_q()['queue']
        late = self.job({'verb': 'start', 'folder': 'proj', 'prompt': 'hello'})
        self.sb._jput(q / f'{late}.json', dict(self.sb._jget(q / f'{late}.json'), created=NOW - 86400))
        other = self.job({'verb': 'start', 'folder': 'proj', 'prompt': 'hello'})
        self.sb._jput(q / f'{other}.json', dict(self.sb._jget(q / f'{other}.json'), account='gone'))
        (q / 'bbbbbbbbbbbb.json').write_text('{"verb": "sta')
        (q / 'cccccccccccc.claimed').write_text('{}')  # left by a launcher that died before it said that it ran
        self.drain()
        with mock.patch.object(self.sb, 'IS_WIN', True):
            unpicked = self.job({'verb': 'start', 'folder': 'proj'})
            got = [self.sb.rpc({'verb': 'job', 'id': unpicked}, NOW + 700, agents=[])]
        got += [self.sb.rpc({'verb': 'job', 'id': i}, NOW + 6, agents=[]) for i in (late, other, 'bbbbbbbbbbbb', 'cccccccccccc')]
        self.assertEqual([(r['state'], r.get('unstarted')) for r in got], [('error', True)] * 5, got)
        self.assertEqual(self.launched, [])

    def test_unpicked_job_times_out_readably(self):
        with mock.patch.object(self.sb, 'IS_WIN', True):
            jid = self.job({'verb': 'start', 'folder': 'proj'})
            r = self.sb.rpc({'verb': 'job', 'id': jid}, NOW + 700, agents=[])
        self.assertEqual(r['state'], 'error')
        self.assertIn('Nothing picked this up', r['error'])

    def test_continue_with_handoff_text_seeds_the_new_session(self):
        jid = self.job({'verb': 'start', 'folder': 'proj', 'handoff_text': '# Handoff\nFROM OTHER MACHINE', 'name': 'Moved'})
        self.drain()
        prompt = self.launched[0]['argv'][-1]
        self.assertRegex(prompt, r'^\[switchboard:[0-9a-f]+\]')
        out = self.sb.handle_hook({'hook_event_name': 'UserPromptSubmit', 'session_id': 'S9', 'transcript_path': '/none',
                                   'prompt': prompt}, NOW + 10, None)
        self.assertIn('FROM OTHER MACHINE', out['hookSpecificOutput']['additionalContext'])
        again = self.sb.handle_hook({'hook_event_name': 'UserPromptSubmit', 'session_id': 'S9', 'transcript_path': '/none',
                                     'prompt': prompt}, NOW + 11, None)
        self.assertIsNone(again)   # seed is single-use


class HomeFolderTest(JobBase):
    """Claude Code will not run a background session in the home folder; the Laptop's root is home."""
    def setUp(self):
        super().setUp()
        self.home = self.tmp / 'home'
        self.home.mkdir()
        os.environ.update(SB_USER_HOME=str(self.home), SB_ROOT=str(self.home))
        self.mem = self.cdir / 'projects' / self.sb.re.sub(r'[^A-Za-z0-9]', '-', str(self.home.resolve())) / 'memory'
        self.mem.mkdir(parents=True)
        (self.mem / 'MEMORY.md').write_text('- [Canvas](canvas.md)')
        self.transcript(SID_A, str(self.home), NOW - 60, title='Kitchen / remodel')
        self.sb.rpc({'verb': 'list'}, NOW, agents=[])

    def tearDown(self):
        os.environ.pop('SB_USER_HOME', None)
        super().tearDown()

    def test_fresh_from_home_continues_in_a_trusted_folder_with_the_same_memory(self):
        from tests.helpers import require_junction
        require_junction(self.mem.parent)
        (self.home / 'Desktop' / 'Claude').mkdir(parents=True)  # a Claude folder on the Desktop is used when there is one
        jid = self.job({'verb': 'fresh', 'sid': SID_A})
        self.drain()
        r = self.sb.rpc({'verb': 'job', 'id': jid}, NOW + 6, agents=[])
        stand_in = (self.home / 'Desktop' / 'Claude').resolve()
        self.assertEqual((r['state'], Path(self.launched[0]['cwd'])), ('done', stand_in))
        self.assertTrue(json.loads(self.cjson.read_text())['projects'][self.sb.trust_key(stand_in)]['hasTrustDialogAccepted'])
        link = self.cdir / 'projects' / self.sb.re.sub(r'[^A-Za-z0-9]', '-', str(stand_in)) / 'memory'
        self.assertEqual((link / 'MEMORY.md').read_text(), '- [Canvas](canvas.md)')
        self.assertFalse(json.loads(self.cjson.read_text())['projects'].get(self.sb.trust_key(self.home.resolve())))
        self.sb.launch_dir(str(self.home))  # a second time leaves the link alone
        self.assertTrue(os.path.samefile(link, self.mem))  # a symlink, on Windows a junction
        (link / 'new.md').write_text('learned in the new chat')
        self.assertEqual((self.mem / 'new.md').read_text(), 'learned in the new chat')

    def work_memory(self):
        d = self.home / 'Claude'
        return d, self.cdir / 'projects' / self.sb.re.sub(r'[^A-Za-z0-9]', '-', str(self.home.resolve() / 'Claude')) / 'memory'

    def test_an_empty_memory_folder_makes_room_for_the_link(self):
        from tests.helpers import require_junction
        require_junction(self.mem.parent)
        _, link = self.work_memory()  # Claude Code made it, in a chat that had started without the memory
        link.mkdir(parents=True)
        self.job({'verb': 'fresh', 'sid': SID_A})
        self.drain()
        self.assertEqual((len(self.launched), (link / 'MEMORY.md').read_text()), (1, '- [Canvas](canvas.md)'))

    def test_a_memory_that_cannot_come_along_is_said_before_anything_starts(self):
        _, link = self.work_memory()
        link.mkdir(parents=True)
        (link / 'MEMORY.md').write_text('its own')
        r = self.sb.rpc({'verb': 'fresh', 'sid': SID_A}, NOW, agents=[])
        self.assertEqual((r['ok'], 'a memory of its own' in r['error'], 'start fresh again' in r['error']), (False, True, True), r)
        self.drain()
        self.assertEqual(self.launched, [])
        self.job({'verb': 'fresh', 'sid': SID_A})  # again: the person knows
        self.drain()
        self.assertEqual(len(self.launched), 1)
        self.assertEqual(((link / 'MEMORY.md').read_text(), (self.mem / 'MEMORY.md').read_text()), ('its own', '- [Canvas](canvas.md)'))
        r = self.sb.rpc({'verb': 'fresh', 'sid': SID_A}, NOW + 7200, agents=[])  # much later it's said again
        self.assertFalse(r['ok'], r)

    def test_a_link_that_cannot_be_made_or_leads_nowhere_is_said_and_logged(self):
        def refused(target, link):
            raise PermissionError(13, 'no')

        def nowhere(target, link):
            link.mkdir() if os.name == 'nt' else link.symlink_to(self.tmp / 'gone', target_is_directory=True)
        for how in (refused, nowhere):
            with self.subTest(how.__name__), mock.patch.object(self.sb, '_dir_link', how), mock.patch.object(self.sb, 'log') as log:
                (self.sb.paths()['state'] / 'memory-told.json').unlink(missing_ok=True)
                r = self.sb.rpc({'verb': 'fresh', 'sid': SID_A}, NOW, agents=[])
                self.assertIn("couldn't be linked", r.get('error') or '', r)
                self.assertIn("memory isn't shared", str(log.call_args_list))
                self.assertFalse(os.path.lexists(self.work_memory()[1]))
                self.assertEqual((self.mem / 'MEMORY.md').read_text(), '- [Canvas](canvas.md)')

    def test_a_home_folder_without_a_memory_asks_nothing(self):
        (self.mem / 'MEMORY.md').unlink()
        _, link = self.work_memory()
        link.mkdir(parents=True)
        (link / 'MEMORY.md').write_text('its own')
        self.job({'verb': 'fresh', 'sid': SID_A})
        self.drain()
        self.assertEqual((len(self.launched), (link / 'MEMORY.md').read_text()), (1, 'its own'))

    def test_new_session_in_the_home_folder_does_too(self):
        with mock.patch.object(self.sb, 'machine_name', lambda: 'laptop'):
            self.job({'verb': 'start', 'folder': '', 'prompt': 'plan my week'})
        self.drain()
        self.assertEqual(Path(self.launched[0]['cwd']), (self.home / 'Claude').resolve())

    def test_other_folders_are_untouched(self):
        (self.home / 'proj').mkdir()
        self.assertEqual(self.sb.launch_dir(str(self.home / 'proj')), str(self.home / 'proj'))
        self.assertFalse((self.home / 'Desktop' / 'Claude').exists())

    def test_resume_of_a_home_chat_explains_what_to_do(self):
        jid = self.job({'verb': 'resume', 'sid': SID_A})
        self.drain(runner=self.runner(rc=1, out='Workspace not trusted. The home directory is trusted one session at a time'))
        self.assertEqual(Path(self.launched[0]['cwd']), self.home.resolve())
        r = self.sb.rpc({'verb': 'job', 'id': jid}, NOW + 6, agents=[])
        self.assertIn('Start fresh', r['error'])

    def test_a_failed_start_fresh_keeps_the_held_message(self):
        (self.mem / 'MEMORY.md').unlink()
        self.mem.rmdir()  # no memory to share, so a failed launch can be tested without junctions
        self.sb.held_set(SID_A, 'send the essay', NOW)
        self.job({'verb': 'fresh', 'sid': SID_A})
        self.drain(runner=self.runner(rc=1, out='claude exited badly'))
        self.assertEqual(self.sb.held_get(SID_A)['prompt'], 'send the essay')


class CarryOverTest(JobBase):
    """A chat that continues an old one can do what the old one did."""
    def old_chat(self, extra=(), model='claude-opus-5-5'):
        rows = [dict(user('2026-10-01T00:00:01Z', 'look at canvas'), cwd=str(self.root / 'proj')),
                {'type': 'assistant', 'timestamp': '2026-10-01T00:00:02Z', 'effort': 'medium',
                 'message': {'model': model, 'content': [{'type': 'tool_use', 'name': 'Read', 'input': {}}],
                             'usage': {'input_tokens': 9}}},
                *extra,
                {'type': 'ai-title', 'aiTitle': 'Canvas', 'sessionId': SID_A}]
        p = write_transcript(self.cdir / 'projects' / 'p1', rows, name=f'{SID_A}.jsonl')
        os.utime(p, (NOW - 60, NOW - 60))
        self.sb.rpc({'verb': 'list'}, NOW, agents=[])
        return p

    def chrome_use(self):
        return {'type': 'assistant', 'timestamp': '2026-10-01T00:00:03Z', 'effort': 'xhigh',
                'message': {'model': 'claude-opus-5-5', 'content': [{'type': 'tool_use', 'name': 'mcp__claude-in-chrome__navigate',
                                                                    'input': {'url': 'https://camino.instructure.com'}}]}}

    def argv(self):
        return self.launched[0]['argv']

    def test_fresh_keeps_chrome_and_effort(self):
        self.old_chat([self.chrome_use()])
        self.job({'verb': 'fresh', 'sid': SID_A})
        self.drain()
        a = self.argv()
        self.assertIn('--chrome', a)
        self.assertEqual(a[a.index('--effort') + 1], 'xhigh')
        self.assertNotIn('--model', a)  # Opus is the default; passing it would drop the 1M context setting

    def test_a_chat_that_only_mentions_chrome_does_not_get_it(self):
        self.old_chat([user('2026-10-01T00:00:04Z', 'what does mcp__claude-in-chrome__navigate do?')])
        self.job({'verb': 'fresh', 'sid': SID_A})
        self.drain()
        self.assertNotIn('--chrome', self.argv())

    def test_ultracode_and_sonnet_carry_over(self):
        self.old_chat([{'type': 'attachment', 'attachment': {'type': 'ultra_effort_enter'}}])
        self.assertEqual(self.sb.carry_over(self.cdir / 'projects' / 'p1' / f'{SID_A}.jsonl')['effort'], 'ultracode')
        self.job({'verb': 'resume', 'sid': SID_A})
        self.drain()
        a = self.argv()
        self.assertEqual(a[a.index('--effort') + 1], 'ultracode')
        self.assertNotIn('--model', a)  # the machine's own Opus (opus[1m] in settings stays 1M), never one forced on it
        p = self.old_chat([{'type': 'attachment', 'attachment': {'type': 'ultra_effort_enter'}},
                           {'type': 'attachment', 'attachment': {'type': 'ultra_effort_exit'}}], model='claude-sonnet-5-5')
        self.assertEqual(self.sb.carry_over(p, 'claude-sonnet-5-5'), {'effort': 'medium', 'model': 'sonnet'})

    def test_a_stopped_background_chat_resumes_with_its_own_options(self):
        self.old_chat([self.chrome_use()])
        agents = [{'sessionId': SID_A, 'id': 'aaaaaaaa', 'kind': 'background', 'status': 'stopped'}]
        self.assertTrue(self.sb.rpc({'verb': 'resume', 'sid': SID_A}, NOW, agents=agents)['ok'])
        self.drain()
        self.assertNotIn('--chrome', self.argv())

    def test_continue_hands_over_what_the_chat_could_do(self):
        self.old_chat([self.chrome_use()])
        self.sb.handoff_path(SID_A).write_text('# Handoff')
        r = self.sb.rpc({'verb': 'handoff_text', 'sid': SID_A}, NOW, agents=[])
        self.assertEqual(r['carry'], {'chrome': True, 'effort': 'xhigh'})
        self.job({'verb': 'start', 'folder': 'proj', 'handoff_text': '# Handoff', 'from': 'Laptop', 'chrome': True, 'effort': 'xhigh'})
        self.drain()
        self.assertIn('--chrome', self.argv())
        self.assertFalse(self.sb.rpc({'verb': 'start', 'folder': 'proj', 'effort': 'turbo'}, NOW, agents=[])['ok'])

    def test_start_fresh_stops_an_idle_background_original(self):
        self.old_chat()
        agents = [{'sessionId': SID_A, 'id': 'aaaaaaaa', 'kind': 'background', 'status': 'idle'}]
        self.sb.claude_agents = lambda: agents
        self.job({'verb': 'fresh', 'sid': SID_A})
        self.drain()
        self.assertIn(['stop', 'aaaaaaaa'], self.calls)

    def test_start_fresh_leaves_a_busy_or_terminal_original_alone(self):
        self.old_chat()
        for a in ({'sessionId': SID_A, 'id': 'aaaaaaaa', 'kind': 'background', 'status': 'busy'},
                  {'sessionId': SID_A, 'kind': 'interactive', 'status': 'idle', 'pid': 7}):
            self.sb.claude_agents = lambda a=a: [a]
            self.job({'verb': 'fresh', 'sid': SID_A})
            self.drain()
        self.assertEqual([c for c in self.calls if c[0] == 'stop'], [])


class SessionJobTest(JobBase):
    def test_stop_reason_survives_a_failed_last_turn(self):
        path = self.transcript(SID_A, str(self.root / 'proj'), NOW - 60)
        with Path(path).open('a') as f:
            f.write('\n' + json.dumps(dict(type='assistant', message={'content': 'Limit reached.'},
                                          isApiErrorMessage=True, error='rate_limit')) + '\n')
        os.utime(path, (NOW - 30, NOW - 30))
        agents = [dict(sessionId=SID_A, id='aaaaaaaa', kind='background', status='stopped', state='stopped')]
        def listed():
            return self.sb.rpc({'verb': 'list'}, NOW, agents=agents)['sessions'][0]
        row = listed()
        self.assertEqual(row['state'], 'failed')
        self.assertTrue(row['user_stopped'])
        self.sb.log_event('stop', NOW, sid=SID_A, by='idle')
        self.assertTrue(listed()['auto_sleep'])

    def test_stale_relaunch_cannot_replace_same_chat_twice(self):
        self.transcript(SID_A, str(self.root / 'proj'), NOW - 60)
        jid = self.job(dict(verb='resume', sid=SID_A, relaunch=True, message=True, prompt='Update'))
        by = {'machine': self.sb.machine_name(), 'sid': SID_B}
        self.sb.mark_replaced(SID_A, 'resumed', NOW, by)
        self.drain()
        self.assertFalse(self.launched)
        r = self.sb.rpc({'verb': 'job', 'id': jid}, NOW + 6, agents=[])  # what the server follows (App._follow)
        self.assertEqual((r['state'], r['before_send'], r['unstarted'], r['moved']), ('error', True, True, by))
        self.job(dict(verb='resume', sid=SID_A))  # Start on the older chat in the list of replaced ones still opens it
        self.drain()
        self.assertEqual(len(self.launched), 1)

    def setUp(self):
        super().setUp()
        self.t = self.transcript(SID_A, str(self.root / 'proj'), NOW - 60)
        self.sb.rpc({'verb': 'list'}, NOW, agents=[])

    def test_resume_uses_session_cwd(self):
        self.job({'verb': 'resume', 'sid': SID_A})
        self.drain()
        l = self.launched[0]
        self.assertEqual(Path(l['cwd']), (self.root / 'proj').resolve())
        self.assertIn('--resume', l['argv'])

    def test_fresh_makes_handoff_then_seeds_with_held_message(self):
        self.sb.held_set(SID_A, 'fix the lights', NOW)
        made = []
        self.job({'verb': 'fresh', 'sid': SID_A})
        self.drain(make_handoff=lambda tp, sid: made.append(sid) or self.sb.handoff_path(sid).write_text('HANDOFF BODY'))
        self.assertEqual(made, [SID_A])
        prompt = self.launched[0]['argv'][-1]
        self.assertIn('fix the lights', prompt)
        self.assertIsNone(self.sb.held_get(SID_A))
        out = self.sb.handle_hook({'hook_event_name': 'UserPromptSubmit', 'session_id': 'S9', 'transcript_path': '/none',
                                   'prompt': prompt}, NOW + 10, None)
        self.assertIn('HANDOFF BODY', out['hookSpecificOutput']['additionalContext'])
        # the context names the old chat's handoff file, so the new chat links back to it even with a short handoff
        self.assertEqual(self.sb._handoff_ref([out['hookSpecificOutput']['additionalContext']], 'S9'), SID_A)

    def test_handoff_close_stops_background_session(self):
        agents = [{'sessionId': SID_A, 'id': 'aaaaaaaa', 'kind': 'background', 'status': 'idle'}]
        r = self.sb.rpc({'verb': 'handoff', 'sid': SID_A, 'close': True}, NOW, agents=agents)
        self.sb.claude_agents = lambda: agents
        self.drain()
        self.assertTrue(self.sb.handoff_path(SID_A).exists())
        self.assertIn(['stop', 'aaaaaaaa'], self.calls)
        self.assertEqual(self.sb.rpc({'verb': 'job', 'id': r['job']}, NOW + 6, agents=[])['state'], 'done')

    def test_handoff_text(self):
        self.sb.handoff_path(SID_A).write_text('TEXT')
        self.assertEqual(self.sb.rpc({'verb': 'handoff_text', 'sid': SID_A}, NOW, agents=[])['text'], 'TEXT')


class QueueTest(JobBase):
    def test_drain_is_single_flight(self):
        self.job({'verb': 'start', 'folder': 'proj'})
        lock = self.sb.paths_q()['queue'] / '.lock'
        lock.write_text(str(NOW))
        self.drain()
        self.assertEqual(self.launched, [])
        lock.write_text(str(NOW - 2000))   # stale lock
        self.drain()
        self.assertEqual(len(self.launched), 1)


class LauncherInstallTest(unittest.TestCase):
    def test_windows_task_xml(self):
        from tests.helpers import fresh_sb
        sb = fresh_sb(tempfile.mkdtemp())
        x = sb.launcher_task_xml('C:\\Python\\pythonw.exe', 'C:/Users/you/.claude/switchboard/sb.py', 'DESKTOP\\me')
        self.assertIn('<LogonType>InteractiveToken</LogonType>', x)
        self.assertIn('pythonw.exe', x)
        self.assertIn('launch-queue', x)
        self.assertNotIn('<TimeTrigger>', x)


if __name__ == '__main__':
    unittest.main()


class CliTest(JobBase):
    def test_rpc_cli_reads_stdin_and_prints_json(self):
        import io, sys
        with mock.patch.object(sys, 'stdin', io.StringIO('{"verb": "folders"}')), mock.patch.object(sys, 'stdout', io.StringIO()) as out:
            self.assertEqual(self.sb.main(['sb.py', 'rpc']), 0)
        self.assertTrue(json.loads(out.getvalue())['ok'])
        with mock.patch.object(sys, 'stdin', io.StringIO('not json')), mock.patch.object(sys, 'stdout', io.StringIO()) as out:
            self.sb.main(['sb.py', 'rpc'])
        self.assertFalse(json.loads(out.getvalue())['ok'])

    def test_install_retires_the_launch_agent_and_spawns_nothing_over_ssh(self):
        home = self.tmp / 'home'; (home / '.claude').mkdir(parents=True)
        la = home / 'Library' / 'LaunchAgents'; la.mkdir(parents=True)
        (la / f'{self.sb.LAUNCHER_LABEL}.plist').write_text('old')
        spawned = []
        with mock.patch.object(self.sb, 'IS_WIN', False), mock.patch.object(self.sb, '_spawn_launcher', lambda: spawned.append(1)), \
             mock.patch.object(self.sb.subprocess, 'run', lambda *a, **k: None):
            self.sb.install(home=home)
        self.assertFalse((la / f'{self.sb.LAUNCHER_LABEL}.plist').exists())
        self.assertEqual(spawned, [])

    def test_session_start_heals_the_launcher(self):
        healed = []
        self.sb.ensure_launcher = lambda: healed.append(1)
        self.sb.handle_hook({'hook_event_name': 'SessionStart', 'source': 'startup', 'session_id': 'S1', 'transcript_path': '/n'}, NOW, None)
        self.assertEqual(healed, [1])


class WinTaskUserTest(JobBase):
    def test_task_user_comes_from_whoami_not_userdomain(self):
        # Over SSH USERDOMAIN is WORKGROUP, which schtasks cannot map to an account.
        self.assertIn('<UserId>desktop-01gmhu4\\live</UserId>', self.made_by(b'desktop-01gmhu4\\live\r\n'))

    def test_the_task_is_for_the_persons_sid(self):
        # whoami prints a name in the console's own letters: José comes back wrong, or not as text at all
        xml = self.made_by(b'"pc\\jos\x82","S-1-5-21-1-2-3-1001"\r\n')
        self.assertIn('<UserId>S-1-5-21-1-2-3-1001</UserId>', xml)

    def test_a_task_an_administrator_made_says_what_to_do(self):
        with self.assertRaisesRegex(RuntimeError, 'made as administrator before, run this once'):
            self.made_by(b'x', made=1)

    def made_by(self, who, made=0):
        seen = {}
        class R:
            def __init__(self, out='', rc=0): self.returncode, self.stdout, self.stderr = rc, out, ''
        def fake_run(args, **kw):
            if args[0] == 'whoami':
                return R(who.decode() if kw.get('text') else who)
            seen['xml'] = Path(args[args.index('/xml') + 1]).read_text(encoding='utf-16')
            return R(rc=made)
        with mock.patch.object(self.sb, 'IS_WIN', True), mock.patch.object(self.sb.subprocess, 'run', fake_run), \
             mock.patch.dict(os.environ, {'USERDOMAIN': 'WORKGROUP', 'USERNAME': 'live'}):
            self.sb.install_launcher(self.tmp, str(self.tmp / 'sb.py'))
        return seen['xml']


class LauncherHealTest(JobBase):
    def test_heal_runs_at_most_once_a_minute(self):
        calls = []
        self.sb.ensure_launcher = lambda: calls.append(1)
        self.sb.heal_launcher(NOW)
        self.sb.heal_launcher(NOW + 30)
        self.sb.heal_launcher(NOW + 61)
        self.assertEqual(len(calls), 2)

    def test_statusline_heals(self):
        import io, sys
        seen = []
        self.sb.heal_launcher = lambda now: seen.append(now)
        with mock.patch.object(sys, 'stdin', io.StringIO('{"session_id": "S1"}')), mock.patch.object(sys, 'stdout', io.StringIO()):
            self.sb.main(['sb.py', 'statusline'])
        self.assertEqual(len(seen), 1)


class DaemonPipeTest(JobBase):
    def test_launch_returns_while_a_spawned_daemon_keeps_stdout_open(self):
        # `claude --bg` may start the background service, which inherits our stdout; we must not wait for it.
        import sys, time as _t
        child = ('import subprocess, sys; subprocess.Popen([sys.executable, "-c", "import time; time.sleep(20)"]); '
                 'print("backgrounded · 03bf7f41 · x")')
        t0 = _t.time()
        rc, out = self.sb._run_launch([sys.executable, '-c', child], str(self.tmp), dict(os.environ))
        self.assertLess(_t.time() - t0, 10)
        self.assertEqual(rc, 0)
        self.assertEqual(self.sb.parse_bg_id(out + '\n  claude stop 03bf7f41'), '03bf7f41')
        self.assertIn('backgrounded', out)


class CmdOutputTest(JobBase):
    def test_command_output_excludes_stderr(self):
        import sys
        out = self.sb._run_to_file([sys.executable, '-c', 'import sys; print("[]"); print("warn", file=sys.stderr)'], 10, merge=False)[1]
        self.assertEqual(out.strip(), '[]')


class LaunchTimeoutTest(JobBase):
    def test_timeout_reports_what_claude_printed(self):
        import sys
        with self.assertRaises(RuntimeError) as e:
            self.sb._run_to_file([sys.executable, '-c', 'import time; print("Waiting for login", flush=True); time.sleep(10)'], 1)
        self.assertIn('Waiting for login', str(e.exception))


class ResidentLauncherTest(JobBase):
    def test_ensure_spawns_only_when_no_live_launcher(self):
        spawned = []
        with mock.patch.object(self.sb, 'IS_WIN', False):
            self.sb.ensure_launcher(spawn=lambda: spawned.append(1))
            self.assertEqual(spawned, [1])
            self.sb._jput(self.sb.paths_q()['queue'] / '.launcher', {'pid': os.getpid(), 'ts': time.time()})
            self.sb.ensure_launcher(spawn=lambda: spawned.append(1))
            self.assertEqual(spawned, [1])
            self.sb._jput(self.sb.paths_q()['queue'] / '.launcher', {'pid': 999999, 'ts': time.time()})  # dead pid
            self.sb.ensure_launcher(spawn=lambda: spawned.append(1))
            self.assertEqual(spawned, [1, 1])

    def test_daemon_drains_and_exits_when_sb_py_changes(self):
        drained, ticks = [], []
        me = self.tmp / 'sb_copy.py'; me.write_text('x')
        def sleep(_):
            ticks.append(1)
            if len(ticks) == 2:
                os.utime(me, (1, 1))   # a deploy replaced sb.py
        with mock.patch.object(self.sb, 'launch_queue', lambda: drained.append(1)):
            rc = self.sb.launcher_daemon(me=me, sleep=sleep)
        self.assertEqual(rc, 0)
        self.assertEqual(len(drained), 3)
        self.assertFalse((self.sb.paths_q()['queue'] / '.launcher').exists())

    def test_second_daemon_exits_at_once(self):
        self.sb._jput(self.sb.paths_q()['queue'] / '.launcher', {'pid': os.getpid(), 'ts': time.time()})
        with mock.patch.object(self.sb, 'launch_queue', lambda: self.fail('second launcher drained')):
            self.assertEqual(self.sb.launcher_daemon(me=self.tmp / 'nope.py', sleep=lambda _: None), 0)

    def test_launch_queue_command_is_a_no_op_on_mac(self):
        ran = []
        with mock.patch.object(self.sb, 'IS_WIN', False), mock.patch.object(self.sb, 'launch_queue', lambda: ran.append(1) or 0):
            self.assertEqual(self.sb.main(['sb.py', 'launch-queue']), 0)
        self.assertEqual(ran, [])

    def test_list_reports_launcher_and_mac_timeout_says_what_to_do(self):
        with mock.patch.object(self.sb, 'IS_WIN', False):
            r = self.sb.rpc({'verb': 'list'}, NOW, agents=[])
            self.assertEqual(r['launcher']['alive'], False)
            jid = self.job({'verb': 'start', 'folder': 'proj'})
            err = self.sb.rpc({'verb': 'job', 'id': jid}, NOW + 700, agents=[])['error']
        self.assertIn('Open any Claude Code session', err)


class ResumeForkTest(JobBase):
    def test_resume_hides_the_superseded_session(self):
        self.transcript(SID_A, str(self.root / 'proj'), NOW - 60)
        self.sb.rpc({'verb': 'list'}, NOW, agents=[])
        self.job({'verb': 'resume', 'sid': SID_A})
        self.drain()
        sids = [s['sid'] for s in self.sb.rpc({'verb': 'list'}, NOW + 10, agents=[])['sessions']]
        self.assertNotIn(SID_A, sids)

    def test_untitled_session_resumes_under_its_first_prompt(self):
        self.transcript(SID_A, str(self.root / 'proj'), NOW - 60, title=None)
        self.job({'verb': 'resume', 'sid': SID_A})
        self.drain()
        argv = self.launched[0]['argv']
        self.assertEqual(argv[argv.index('--name') + 1], self.sb.name_stamp(NOW) + ' first thing I asked (copy)')

    def test_new_session_without_a_name_is_named_for_its_folder_when_the_message_says_nothing(self):
        self.job({'verb': 'start', 'folder': 'proj', 'prompt': 'hi'})
        self.drain()
        argv = self.launched[0]['argv']
        self.assertEqual(argv[argv.index('--name') + 1], 'proj')

    def test_custom_title_wins(self):
        p = self.transcript(SID_A, str(self.root), NOW - 60, title='AI title')
        with open(p, 'a') as f:
            f.write(json.dumps({'type': 'custom-title', 'customTitle': 'My name', 'sessionId': SID_A}) + '\n')
        os.utime(p, (NOW - 60, NOW - 60))
        self.assertEqual(self.sb.rpc({'verb': 'list'}, NOW, agents=[])['sessions'][0]['title'], 'My name')


class LaunchHealthTest(JobBase):
    def seq_runner(self, ids):
        it = iter(ids)
        def run(argv, cwd, env):
            self.launched.append({'argv': argv})
            return 0, f'  claude stop {next(it)}    stop this session\n'
        return run

    def result(self, jid):
        return self.sb.rpc({'verb': 'job', 'id': jid}, NOW + 10, agents=[])

    def test_stuck_launch_is_stopped_and_retried_once(self):
        jid = self.job({'verb': 'start', 'folder': 'proj', 'prompt': 'hi'})
        self.drain(runner=self.seq_runner(['11111111', '22222222']), live=lambda bg: 'stuck' if bg == '11111111' else 'ready')
        r = self.result(jid)
        self.assertEqual((r['state'], r['bg_id']), ('done', '22222222'))
        self.assertEqual(len(self.launched), 2)
        self.assertIn(['stop', '11111111'], self.calls)

    def test_message_does_not_wait_for_a_web_link(self):
        self.transcript(SID_A, str(self.root / 'proj'), NOW - 60)
        jid = self.job(dict(verb='resume', sid=SID_A, relaunch=True, message=True, prompt='Next'))
        link = mock.Mock(return_value=None)
        with mock.patch.object(self.sb, 'claude_agents', return_value=[]):
            self.drain(find_url=link)
        self.assertEqual(self.result(jid)['state'], 'done')
        link.assert_not_called()

    def test_message_in_launch_queue_reports_a_new_turn_before_sending(self):
        self.transcript(SID_A, str(self.root / 'proj'), NOW - 60)
        jid = self.job(dict(verb='resume', sid=SID_A, relaunch=True, message=True, prompt='Next', queue_if_busy=True))
        row = dict(sessionId=SID_A, status='busy', kind='background', id='11111111')
        with mock.patch.object(self.sb, 'claude_agents', return_value=[row]):
            self.drain()
        result = self.result(jid)
        self.assertTrue(result['before_send'] and result['still_busy'] and result['unstarted'])
        self.assertFalse(self.launched)

    def test_resume_keeps_the_first_lines_indentation(self):
        self.transcript(SID_A, str(self.root / 'proj'), NOW - 60)
        text = '\n    def run():\n        pass\n\n'
        jid = self.job(dict(verb='resume', sid=SID_A, relaunch=True, message=True, prompt=text))
        with mock.patch.object(self.sb, 'claude_agents', return_value=[]):
            self.drain()
        self.assertEqual(self.result(jid)['state'], 'done')
        self.assertIn('    def run():\n        pass', self.launched[0]['argv'])

    def test_missing_program_and_missing_working_directory_are_different(self):
        for path, hint in (('claude', 'installed'), ('work', 'another folder')):
            with mock.patch.object(self.sb, '_run_to_file', side_effect=FileNotFoundError(2, 'missing', path)):
                rc, why = self.sb._run_launch(['claude'], 'work', {})
                self.assertEqual(rc, 127)
                self.assertIn(hint, why)

    def test_missing_folder_offers_another_choice(self):
        with self.assertRaisesRegex(ValueError, 'Choose another folder'):
            self.sb.resolve_folder('never-created-here')

    def test_launch_recovery_keeps_unknown_distinct_from_refusal(self):
        for rc, output, hint in ((0, 'changed output', 'Check Chats'), (1, 'model_not_found', 'another model'),
                                 (1, 'Not logged in', 'sign in'), (1, 'ENOSPC', 'disk is full'),
                                 (1, 'Read-only file system', 'read-only')):
            with self.subTest(output):
                jid = self.job({'verb': 'start', 'folder': 'proj', 'prompt': 'hi'})
                self.drain(runner=self.runner(rc, output))
                result = self.result(jid)
                self.assertIn(hint, result['error'])
                self.assertEqual(bool(result.get('unstarted')), rc != 0)
        self.assertEqual(len(self.launched), 5)

    def test_timeout_does_not_claim_a_hook_is_the_cause(self):
        jid = self.job({'verb': 'start', 'folder': 'proj', 'prompt': 'hi'})
        self.drain(runner=mock.Mock(side_effect=self.sb.ClaudeSlow('timeout')))
        result = self.result(jid)
        self.assertIn('Check Chats', result['error'])
        self.assertIn('MCP', result['error'])
        self.assertFalse(result.get('unstarted'))

    def test_launch_that_never_comes_up_is_a_readable_error(self):
        jid = self.job({'verb': 'start', 'folder': 'proj', 'prompt': 'hi'})
        self.drain(runner=self.seq_runner(['11111111', '22222222']), live=lambda bg: 'stuck')
        r = self.result(jid)
        self.assertEqual(r['state'], 'error')
        self.assertIn('never came up', r['error'])
        self.assertIn(['stop', '22222222'], self.calls)

    def test_launch_reuses_only_a_ready_session_id(self):
        for sid in (SID_A, None, 'not-a-session'):
            jid = self.job({'verb': 'start', 'folder': 'proj', 'prompt': 'hello'})
            rows = [{'id': 'other', 'pid': 2, 'sessionId': SID_B},
                    {'id': '3022c163', 'pid': 9, 'sessionId': sid}]
            with mock.patch.object(self.sb, 'claude_agents', return_value=rows), \
                    mock.patch.object(self.sb, 'bg_session_id', return_value=SID_B) as lookup:
                self.drain(live=self.sb.wait_live)
            self.assertEqual(lookup.call_count, int(sid != SID_A))
            self.assertEqual(self.sb._jget(self.sb.paths_q()['queue'] / f'{jid}.result.json')['sid'], SID_A if sid == SID_A else SID_B)

    def test_link_lookup_keeps_the_ready_id_without_listing_again(self):
        with mock.patch.object(self.sb, 'run_claude_cmd', return_value=''), mock.patch.object(
                self.sb, 'claude_dir', return_value=self.cdir) as dirs, mock.patch.object(self.sb, 'claude_agents') as agents:
            self.assertIsNone(self.sb.find_url('abcd1234', wait=0, sid=SID_A))
            dirs.assert_called_once()
            agents.assert_not_called()

    def test_launch_receipt_belongs_to_one_account(self):
        bg = 'abcd1234'
        rows = [dict(id=bg, account='default', pid=9, sessionId=SID_A)]
        with self.sb.as_account('work'), mock.patch.object(self.sb, 'claude_agents', return_value=rows):
            self.assertEqual(self.sb.wait_live(bg, wait=0), 'unknown')
            self.assertIsNone(self.sb.bg_session_id(bg))
            rows.append(dict(id=bg, account='work', pid=10, sessionId=SID_B))
            ready = {}
            self.assertEqual(self.sb.wait_live(bg, wait=0, ready=ready), 'ready')
            self.assertEqual(ready['sessionId'], SID_B)
            self.assertEqual(self.sb.bg_session_id(bg), SID_B)
            self.assertNotIn('sid', self.sb._master_ticket(dict(bg_id=bg)))
            self.assertEqual(self.sb._master_ticket(dict(bg_id=bg, account='work'))['sid'], SID_B)
            rows.append(dict(id=bg, account='work', pid=11, sessionId=SID_A))
            self.assertEqual(self.sb.wait_live(bg, wait=0), 'unknown')
            self.assertIsNone(self.sb.bg_session_id(bg))

    def test_background_row_without_id_is_not_a_confirmed_failed_launch(self):
        rows = [dict(kind='background', sessionId=SID_A, status='busy')]
        with mock.patch.object(self.sb, 'claude_agents', return_value=rows):
            self.assertEqual(self.sb.wait_live('abcd1234', wait=0), 'unknown')
            with mock.patch.object(self.sb, 'stop_bg', side_effect=OSError()), self.assertRaises(self.sb.RpcError):
                self.sb.end_bg('abcd1234')

    def test_wait_live_reads_the_agent_pid(self):
        seen = iter([[{'id': 'abcd1234', 'state': 'blocked'}], [{'id': 'abcd1234', 'pid': 9, 'status': 'idle'}]])
        delays = []
        with mock.patch.object(self.sb, 'claude_agents', lambda: next(seen)):
            self.assertEqual(self.sb.wait_live('abcd1234', wait=5, sleep=delays.append), 'ready')
        self.assertEqual(delays, [0.1])
        with mock.patch.object(self.sb, 'claude_agents', lambda: [{'id': 'abcd1234', 'state': 'blocked'}]):
            self.assertEqual(self.sb.wait_live('abcd1234', wait=0, sleep=lambda _: None), 'stuck')


class StoppedBackgroundTest(JobBase):
    STOPPED = {'id': 'aaaaaaaa', 'kind': 'background', 'sessionId': SID_A, 'state': 'done'}

    def test_list_marks_a_stopped_background_session(self):
        self.transcript(SID_A, str(self.root / 'proj'), NOW - 60)
        s = self.sb.rpc({'verb': 'list'}, NOW, agents=[self.STOPPED])['sessions'][0]
        self.assertEqual((s['kind'], s['status']), ('background', 'stopped'))

    def test_resume_continues_a_stopped_background_session_in_place(self):
        self.transcript(SID_A, str(self.root / 'proj'), NOW - 60)
        r = self.sb.rpc({'verb': 'resume', 'sid': SID_A}, NOW, agents=[self.STOPPED])
        self.assertTrue(r['ok'], r)
        self.drain()
        self.assertEqual(self.launched[0]['argv'][1:], ['--bg', '--resume', SID_A])
        sids = [x['sid'] for x in self.sb.rpc({'verb': 'list'}, NOW + 10, agents=[])['sessions']]
        self.assertIn(SID_A, sids)

    def test_resume_of_a_running_background_chat_opens_it_without_a_copy(self):
        # 2026-10-13: two clicks on Resume for a running chat started two copies, and each one hid the rest
        self.transcript(SID_A, str(self.root / 'proj'), NOW - 60)
        running = dict(self.STOPPED, state='blocked', status='idle')
        jid = self.job({'verb': 'resume', 'sid': SID_A})
        with mock.patch.object(self.sb, 'claude_agents', lambda: [running]):
            self.drain()
        self.assertEqual(self.launched, [])
        r = self.sb.rpc({'verb': 'job', 'id': jid}, NOW + 10, agents=[running])
        self.assertEqual((r['state'], r['bg_id'], r['sid']), ('done', 'aaaaaaaa', SID_A))
        sids = [x['sid'] for x in self.sb.rpc({'verb': 'list'}, NOW + 10, agents=[running])['sessions']]
        self.assertIn(SID_A, sids)

    def test_a_relaunch_with_a_message_resumes_and_sends_it(self):
        # the in-chat computer_use tool: the chat comes back and is told to carry on, with no one typing
        self.transcript(SID_A, str(self.root / 'proj'), NOW - 60)
        running = dict(self.STOPPED, state='blocked', status='idle')
        r = self.sb.rpc({'verb': 'resume', 'sid': SID_A, 'relaunch': True, 'prompt': 'Computer use is on. Carry on.'},
                        NOW, agents=[running])
        self.assertTrue(r['ok'], r)
        with mock.patch.object(self.sb, 'claude_agents', lambda: [running]), \
                mock.patch.object(self.sb, 'run_claude_cmd', lambda *a, **k: 'stopped aaaaaaaa'):
            self.drain()
        a = self.launched[0]['argv']
        self.assertEqual(a[a.index('--resume') + 1:], [SID_A, 'Computer use is on. Carry on.'])
        # from the chat's own computer_use call, left on this machine: a server that predates it sends no prompt
        self.sb.carry_set(SID_A, 'From the tool.', NOW)
        self.assertTrue(self.sb.rpc({'verb': 'resume', 'sid': SID_A, 'relaunch': True}, NOW + 60, agents=[running])['ok'])
        with mock.patch.object(self.sb, 'claude_agents', lambda: [running]), \
                mock.patch.object(self.sb, 'run_claude_cmd', lambda *a, **k: 'stopped aaaaaaaa'):
            self.drain()
        a = self.launched[-1]['argv']
        self.assertEqual(a[a.index('--resume') + 1:], [SID_A, 'From the tool.'])
        for bad in (5, 'x' * 30_000):
            self.assertFalse(self.sb.rpc({'verb': 'resume', 'sid': SID_A, 'relaunch': True, 'prompt': bad}, NOW,
                                         agents=[running])['ok'])

    def test_the_chat_hears_of_computer_use_only_as_it_is(self):
        self.transcript(SID_A, str(self.root / 'proj'), NOW - 60)
        idle = dict(self.STOPPED, state='blocked', status='idle')
        for kw, on, want in (({'computer': True}, True, 'Computer use is on in this chat now'),
                             ({'computer': True}, False, 'Computer use is not on'),  # its settings could not be written
                             ({'computer': False}, False, 'Computer use is not on'), ({'model': 'opus'}, False, 'Computer use is not on'),
                             ({'model': 'opus'}, True, 'Computer use is on in this chat now')):
            with self.subTest(kw=kw, on=on):
                with mock.patch.object(self.sb.time, 'time', lambda: NOW):
                    self.sb.mcp_tool('computer_use', {'next': 'open the page'}, call=lambda *a: {'ok': True, 'job': 's-1'}, me='desk', sid=SID_A)
                with mock.patch.object(self.sb, 'computer_use_on', lambda cwd, cj=None: on), mock.patch.object(self.sb, 'set_computer_use', lambda *a: True), \
                        mock.patch.object(self.sb, 'claude_agents', lambda: [idle]), mock.patch.object(self.sb, 'run_claude_cmd', lambda *a, **k: 'stopped aaaaaaaa'):
                    r = self.sb.rpc(dict({'verb': 'resume', 'sid': SID_A, 'relaunch': True, 'message': True, 'prompt': 'First.\n\nSecond.',
                                          'carry_at': 6}, **kw), NOW, agents=[idle])
                    self.assertTrue(r['ok'], r)
                    self.drain()
                said = self.launched[-1]['argv'][-1]
                self.assertRegex(said, r'(?s)^First\.\s+\[switchboard\] ' + want + r'.*open the page\s+Second\.$')

    def test_a_copy_never_marks_its_source_as_replaced_by_itself(self):
        self.transcript(SID_A, str(self.root / 'proj'), NOW - 60)
        self.job({'verb': 'resume', 'sid': SID_A})
        with mock.patch.object(self.sb, 'bg_session_id', lambda bg: SID_A):
            self.drain()
        marks = self.sb._jget(self.sb.paths()['state'] / 'replaced.json') or {}
        self.assertNotIn(SID_A, marks)

    def test_agents_include_stopped_ones(self):
        self.sb.run_claude_cmd = lambda args, **kw: self.calls.append(args) or '[]'
        self.sb.claude_agents()
        self.assertEqual(self.calls[-1], ['agents', '--json', '--all'])


class WakeTest(RpcBase):
    def beat(self):
        self.sb._jput(self.sb.paths_q()['queue'] / '.launcher', {'pid': os.getpid(), 'ts': time.time()})

    def test_queueing_on_a_mac_with_no_launcher_wakes_one(self):
        detached = []
        with mock.patch.object(self.sb, 'IS_WIN', False), mock.patch.object(self.sb, '_detach', lambda argv: detached.append(argv)):
            self.sb.trigger_launcher()
            self.assertEqual(detached[0][-1], 'wake')
            self.beat()
            self.sb.trigger_launcher()
        self.assertEqual(len(detached), 1)

    def test_wake_asks_claude_for_a_promptless_session_then_removes_it(self):
        ran = []
        def run(argv, cwd):
            ran.append((argv, cwd))
            return 0, '  claude stop abcd1234    stop this session\n'
        with mock.patch.object(self.sb, '_claude_exe', lambda: 'claude'):
            ok = self.sb.wake_launcher(run=run, sleep=lambda _: self.beat())
        self.assertTrue(ok)
        wd = self.sb.SB_HOME / 'wake'
        self.assertEqual(ran, [(['claude', '--bg', '--name', 'switchboard-wake'], str(wd))])
        trusted = json.loads(self.cjson.read_text())['projects']
        self.assertTrue(trusted[self.sb.trust_key(wd)]['hasTrustDialogAccepted'])
        self.assertEqual(self.calls[-2:], [['stop', 'abcd1234'], ['rm', 'abcd1234']])

    def test_wake_is_single_flight(self):
        self.sb._jput_text(self.sb.paths_q()['queue'] / '.waking', str(time.time()))
        self.assertFalse(self.sb.wake_launcher(run=lambda *a: self.fail('second wake ran'), sleep=lambda _: None))


class MacQueuedJobTest(JobBase):
    def test_mac_job_fails_fast_when_no_launcher_came_up(self):
        jid = self.job({'verb': 'start', 'folder': 'proj'})
        with mock.patch.object(self.sb, 'IS_WIN', False):
            self.assertEqual(self.sb.rpc({'verb': 'job', 'id': jid}, NOW + 20, agents=[])['state'], 'queued')
            r = self.sb.rpc({'verb': 'job', 'id': jid}, NOW + 90, agents=[])
        self.assertEqual(r['state'], 'error')
        self.assertIn('Open any Claude Code session', r['error'])


class WakeRetryTest(WakeTest):
    def test_wake_tries_a_second_session_when_the_first_starts_no_launcher(self):
        ids = iter(['aaaa1111', 'bbbb2222'])
        ran = []
        def run(argv, cwd):
            ran.append(argv)
            return 0, f'  claude stop {next(ids)}    stop this session\n'
        ticks = []
        def sleep(_):
            ticks.append(1)
            if len(ran) == 2:
                self.beat()
        with mock.patch.object(self.sb, '_claude_exe', lambda: 'claude'):
            ok = self.sb.wake_launcher(run=run, sleep=sleep, wait=0.05)
        self.assertTrue(ok)
        self.assertEqual(len(ran), 2)
        self.assertIn(['rm', 'aaaa1111'], self.calls)
        self.assertIn(['rm', 'bbbb2222'], self.calls)


class MessageByFileTest(JobBase):
    """A first message the command line cannot carry on this machine reaches the new chat by file instead."""

    def hook(self, prompt):
        return self.sb.handle_hook({'hook_event_name': 'UserPromptSubmit', 'session_id': 'S9', 'transcript_path': '/none',
                                    'prompt': prompt}, NOW + 10, None)

    def test_a_message_that_fits_goes_as_it_is(self):
        self.assertEqual(self.sb.prompt_for_argv('say "hi" & 100%\nplease', NOW, exe='/usr/bin/claude'), 'say "hi" & 100%\nplease')
        self.assertEqual(self.sb.prompt_for_argv('plain words', NOW, exe='C:\\Users\\you\\npm\\claude.cmd'), 'plain words')
        self.assertEqual(list(self.sb.paths_q()['seeds'].glob('*')), [])

    def test_text_a_cmd_shim_cannot_take_goes_by_file(self):
        said = 'say "hi" & 100%\nplease'
        stub = self.sb.prompt_for_argv(said, NOW, exe='C:\\Users\\you\\npm\\claude.cmd')
        self.assertRegex(stub, r'^\[switchboard:[0-9a-f]{12}\] ')
        self.assertEqual(self.sb.cmd_safe(['claude.cmd', stub]), ['claude.cmd', stub])  # the stand-in itself is safe
        ctx = self.hook(stub)['hookSpecificOutput']['additionalContext']
        self.assertIn(said, ctx)
        self.assertIn('current request', ctx)
        self.assertNotIn('fresh session', ctx, 'a plain first message is not a handoff')

    def test_windows_seed_keeps_the_first_indent_and_final_newline(self):
        code = '    if ready:\n\tprint("two  spaces")\n\n'
        stub = self.sb.prompt_for_argv('[switchboard:0123456789ab] ' + code, NOW, exe='claude.cmd')
        self.assertEqual(self.sb.seed_take('0123456789ab', 'msg')[0], code)
        self.assertNotIn(code, stub)

    def test_a_very_long_message_is_read_from_its_file(self):
        said = 'word ' * 30_000
        self.sb.ARG_MAX = 24_000  # as on Windows
        stub = self.sb.prompt_for_argv(said, NOW, exe='claude.exe')
        self.assertLess(len(stub), 200)
        ctx = self.hook(stub)['hookSpecificOutput']['additionalContext']
        self.assertLess(len(ctx), self.sb.INJECT_MAX)
        path = re.search(r'Read the whole file (\S+)', ctx).group(1)
        self.assertEqual(Path(path).read_text(), said)

    def test_start_fresh_with_a_held_message_keeps_both(self):
        self.transcript(SID_A, str(self.root / 'proj'), NOW - 9 * 3600)
        self.sb._claude_exe = lambda: 'C:\\Users\\you\\npm\\claude.cmd'
        self.job({'verb': 'fresh', 'sid': SID_A, 'held': 'fix the "lights" & more'})
        self.drain()
        prompt = self.launched[0]['argv'][-1]
        self.assertNotIn('"', prompt)
        ctx = self.hook(prompt)['hookSpecificOutput']['additionalContext']
        self.assertIn('HANDOFF ' + SID_A, ctx)
        self.assertIn('fix the "lights" & more', ctx)
