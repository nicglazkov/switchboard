"""Launch ordering, handoffs, and incomplete process lists."""
import subprocess
import threading
from unittest import mock

from tests.test_jobs import JobBase
from tests.test_rpc import NOW, SID_A


class LaunchReview(JobBase):
    def test_resume_checks_after_getting_its_turn(self):
        gate = threading.Lock()
        running = {'sessionId': SID_A, 'id': 'aaaaaaaa', 'kind': 'background', 'status': 'idle'}
        self.sb.claude_agents = lambda: [running] if gate.locked() else []
        job = {'verb': 'resume', 'sid': SID_A, 'cwd': str(self.root / 'proj'), 'in_place': True}
        r = self.sb._run_job(job, self.runner(), lambda bg: None, None, NOW, live=lambda bg: 'ready', gate=gate)
        self.assertEqual(self.launched, [])
        self.assertEqual(r['bg_id'], 'aaaaaaaa')
        self.assertFalse(gate.locked())

    def test_handoff_timeout_does_not_close_the_chat(self):
        running = {'sessionId': SID_A, 'id': 'aaaaaaaa', 'kind': 'background', 'status': 'idle'}
        self.sb.claude_agents = lambda: [running]
        self.sb.handoff_lock = lambda *args: False
        job = {'verb': 'handoff', 'sid': SID_A, 'transcript': str(self.tmp / 'missing'), 'close': True}
        clock = mock.Mock()
        clock.time.side_effect = range(int(NOW), int(NOW) + 100000, 241)
        with mock.patch.object(self.sb, 'time', clock), mock.patch.object(self.sb, 'end_bg') as end:
            r = self.sb._run_job(job, None, None, None, NOW)
        end.assert_not_called()
        self.assertEqual(r['state'], 'error')

    def test_trust_warning_with_launch_id_never_retries(self):
        self.job({'verb': 'start', 'folder': 'proj', 'prompt': 'hello'})
        with mock.patch.object(self.sb, 'pretrust', return_value=True):
            self.drain(runner=self.runner(rc=1, out='Workspace not trusted. claude stop 3022c163'))
        self.assertEqual(len(self.launched), 1)

    def test_trust_warning_without_id_only_retries_a_quick_refusal(self):
        for rc, limit, attempts in ((0, 20, 1), (1, 0, 1), (1, 20, 2)):
            with self.subTest(rc=rc, limit=limit):
                self.launched.clear()
                self.job({'verb': 'start', 'folder': 'proj', 'prompt': 'hello'})
                with mock.patch.object(self.sb, 'pretrust', return_value=True), \
                        mock.patch.object(self.sb, 'CARRY_RETRY_S', limit):
                    self.drain(runner=self.runner(rc=rc, out='Workspace not trusted.'))
                self.assertEqual(len(self.launched), attempts)

    def test_argument_budget_counts_encoded_size(self):
        for windows in (True, False):
            with mock.patch.object(self.sb, 'IS_WIN', windows), mock.patch.object(self.sb, 'ARG_MAX', 100):
                text = '🌙' * 80
                stub = self.sb.prompt_for_argv(text, NOW, exe='claude.exe')
                self.assertTrue(stub.startswith('[switchboard:'))
                self.assertEqual(self.sb.seed_take(self.sb.SEED_RE.match(stub).group(1), 'msg')[0], text)

    def test_one_missing_command_line_keeps_waiting_notes(self):
        self.sb.claude_procs = lambda: {1: {'name': 'claude'}, 2: {'name': 'claude'}}
        self.sb.is_claude_cli = lambda name: True
        self.sb._cmdlines = lambda pids: {1: ['claude']}
        self.assertEqual(self.sb.seeds_waited_for({'a' * 12}), {'a' * 12})

    def test_failed_process_list_keeps_waiting_notes(self):
        self.sb.IS_WIN = False

        def ps(*args, **kw):
            if kw.get('check'):
                raise subprocess.CalledProcessError(1, 'ps')
            return subprocess.CompletedProcess([], 1, stdout='1 0 128 01:00 ? init\n')
        with mock.patch.object(self.sb.subprocess, 'run', ps):
            self.assertEqual(self.sb.seeds_waited_for({'a' * 12}), {'a' * 12})

    def test_empty_snapshot_keeps_notes_until_processes_can_be_seen(self):
        ids = {'a' * 12}
        with mock.patch.object(self.sb, 'claude_procs', side_effect=[{}, {1: {'name': 'init'}}]):
            self.assertEqual(self.sb.seeds_waited_for(ids), ids)
            self.assertEqual(self.sb.seeds_waited_for(ids), set())

    def test_renamed_background_worker_and_child_need_roster(self):
        self.sb.IS_WIN = False
        self.sb._parent_gone = lambda p, *a: p['ppid'] == 1
        self.sb.codex_pids = lambda: []
        procs = {31: dict(ppid=1, name='claude bg-pty-host', tty='?', age=36000, mb=4),
                 32: dict(ppid=31, name='claude', tty='?', age=36000, mb=4)}
        args = {31: ['claude bg-pty-host'], 32: ['claude']}
        self.assertEqual(self.sb.find_orphans([], procs, {}, cmdlines=lambda pids: args), [])
