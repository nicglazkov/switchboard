"""macOS: a launcher that cannot see into a folder never fails a chat for it.

A launcher has the privacy grants of whatever started it. One started from a context that macOS keeps out of
~/Desktop failed every chat there with Claude Code's own "Can't read the current directory (EPERM)". Now it looks
first, puts the job back for a launcher that can read the folder, and leaves; the helper the node runs starts the
next one. Everything here is faked: folders are temp folders, and "cannot read" is a set of paths."""
import json, os, threading, time, unittest
from pathlib import Path
from unittest import mock
from tests import test_jobs
from tests.test_rpc import NOW, SID_A
from tests.helpers import write_transcript, user, assistant

EPERM = "Can't read the current directory (EPERM). Start Claude Code from a different directory."
SSH_VARS = ('SSH_ORIGINAL_COMMAND', 'SSH_CONNECTION', 'SSH_CLIENT', 'SSH_TTY')


class SightBase(test_jobs.JobBase):
    def setUp(self):
        super().setUp()
        self.sb.IS_MAC = True  # the module is loaded again for every test, so this ends with the test
        self.proj = str((self.root / 'proj').resolve())
        self.dark = set()  # folders this process "cannot read"
        self.real_can_read = self.sb.can_read
        self.sb.can_read = lambda f: str(f) not in self.dark
        self.spawned = []
        self.sb._spawn_launcher = lambda: self.spawned.append(1)

    def q(self):
        return self.sb.paths_q()['queue']

    def result(self, jid):
        return self.sb._jget(self.q() / f'{jid}.result.json')

    def waiting(self, jid):
        return self.sb._jget(self.q() / f'{jid}.json')

    def node(self, ssh=False):
        """As the helper the node runs (or, ssh=True, the one the hub reaches over SSH), with no test guard."""
        env = {k: v for k, v in os.environ.items() if k not in SSH_VARS}
        if ssh:
            env['SSH_CONNECTION'] = '192.0.2.1 50000 192.0.2.2 22'
        stack = mock.patch.dict(os.environ, env, clear=True)
        guard = mock.patch.object(self.sb, '_scratch', lambda: False)

        class Both:
            def __enter__(s):
                stack.start(), guard.start()

            def __exit__(s, *a):
                guard.stop(), stack.stop()
        return Both()

    def log_text(self):
        try:
            return (self.sb.SB_HOME / 'sb.log').read_text(encoding='utf-8')
        except OSError:
            return ''


class HandBackTest(SightBase):
    def test_locked_job_waits_for_next_drain_without_spinning_or_blocking_others(self):
        first, second = [self.job({'verb': 'start', 'folder': 'proj', 'prompt': text}) for text in ('one', 'two')]
        replace = os.replace
        locked = self.q() / (first + '.json')
        attempts = []

        def deny(src, dst, *args, **kw):
            if src == locked:
                attempts.append(src)
                self.assertEqual(len(attempts), 1)
                raise PermissionError('busy')
            return replace(src, dst, *args, **kw)

        with mock.patch.object(os, 'replace', deny):
            self.drain()
        self.assertEqual(attempts, [locked])
        self.assertEqual(self.waiting(first)['prompt'], 'one')
        self.assertEqual(self.result(second)['state'], 'done')
        self.drain()
        self.assertEqual(self.result(first)['state'], 'done')
        self.assertEqual([item['argv'][-1] for item in self.launched], ['two', 'one'])

    def test_windows_wakes_an_unclaimed_job_once_after_the_task_left(self):
        jid = self.job({'verb': 'start', 'folder': 'proj', 'prompt': 'hello'})
        self.triggered.clear()
        with mock.patch.object(self.sb, 'IS_MAC', False), mock.patch.object(self.sb, 'IS_WIN', True):
            for elapsed in (6, 7):
                result = self.sb.rpc_jobs('job', {'id': jid}, NOW + elapsed, None)
                self.assertEqual(result['state'], 'queued')
        self.assertEqual(self.triggered, [1])
        self.drain()
        self.assertEqual(self.result(jid)['state'], 'done')
        self.assertEqual(len(self.launched), 1)

    def test_windows_dead_launcher_claim_is_settled_without_starting_again(self):
        jid = self.job({'verb': 'start', 'folder': 'proj', 'prompt': 'hello'})
        self.triggered.clear()
        os.replace(self.q() / (jid + '.json'), self.q() / (jid + '.claimed'))
        self.sb.lock_take(self.q() / '.lock', NOW, self.sb.QUEUE_LOCK_TTL)
        with mock.patch.object(self.sb, 'IS_MAC', False), mock.patch.object(self.sb, 'IS_WIN', True), \
                mock.patch.object(self.sb, '_pid_alive', return_value=False):
            self.assertEqual(self.sb.rpc_jobs('job', {'id': jid}, NOW + 6, None)['state'], 'queued')
            self.assertEqual(self.triggered, [1])
            self.drain()
        self.assertTrue(self.result(jid)['unstarted'])
        self.assertFalse(self.launched)

    def test_a_blind_launcher_hands_the_job_back_and_writes_no_error(self):
        jid = self.job({'verb': 'start', 'folder': 'proj', 'prompt': 'hello'})
        self.dark.add(self.proj)
        self.drain()
        self.assertEqual(self.launched, [], 'Claude Code is never started in a folder it cannot read')
        self.assertIsNone(self.result(jid))
        back = self.waiting(jid)
        self.assertEqual((back['blind'], back['prompt'], back['cwd']), (1, 'hello', self.proj))
        self.assertEqual([n for n in os.listdir(self.q()) if n.endswith('.claimed')], [])
        mark = self.sb._jget(self.q() / '.blind')
        self.assertEqual((mark['pid'], mark['folder']), (os.getpid(), self.proj))
        self.assertEqual(self.sb.rpc({'verb': 'job', 'id': jid}, NOW + 6, agents=[])['state'], 'queued')

    def test_the_next_launcher_runs_it(self):
        jid = self.job({'verb': 'start', 'folder': 'proj', 'prompt': 'hello'})
        self.dark.add(self.proj)
        self.drain()
        self.dark.clear()
        self.drain()
        self.assertEqual(self.result(jid)['state'], 'done')
        self.assertEqual(len(self.launched), 1)
        self.assertEqual(self.launched[0]['argv'][-1], 'hello')

    def test_a_blind_launcher_takes_no_more_jobs(self):
        other = self.root / 'other'
        other.mkdir()
        a = self.job({'verb': 'start', 'folder': 'proj', 'prompt': 'one'})
        b = self.job({'verb': 'start', 'folder': 'other', 'prompt': 'two'})
        os.utime(self.q() / f'{a}.json', (1000, 1000))  # asked first
        os.utime(self.q() / f'{b}.json', (2000, 2000))
        self.dark.add(self.proj)
        self.drain()
        self.assertEqual(self.launched, [])
        self.assertIsNone(self.result(b))
        self.assertNotIn('blind', self.waiting(b), 'the other job waits as it was, uncounted')

    def test_two_hand_backs_at_most_then_one_sentence_that_says_what_to_do(self):
        jid = self.job({'verb': 'start', 'folder': 'proj', 'prompt': 'hello'})
        self.dark.add(self.proj)
        self.drain()
        self.drain()
        self.assertEqual(self.waiting(jid)['blind'], 2)
        self.assertIsNone(self.result(jid))
        self.drain()
        r = self.result(jid)
        self.assertEqual(r['state'], 'error')
        self.assertTrue(r['error'].startswith("macOS isn't letting Switchboard into "), r['error'])
        self.assertIn('System Settings > Privacy & Security > Files and Folders', r['error'])
        self.assertTrue(r['error'].endswith('then try again.'))
        self.assertNotIn(chr(0x2014), r['error'])
        self.assertIsNone(self.waiting(jid))
        self.assertEqual(self.launched, [])
        self.assertIn('failed for privacy after 2 hand-backs', self.log_text())

    def test_the_sentence_names_the_folder_macos_asks_about_and_the_program_to_allow(self):
        home = self.sb.user_home()
        said = self.sb.blind_guidance(home / 'Desktop' / 'work' / 'site')
        self.assertIn('into ~/Desktop. On this Mac', said)
        self.assertIn('turn it on for the app that runs Claude Code', said)
        node = Path(os.environ['SB_NODE_JSON'])
        node.parent.mkdir(parents=True, exist_ok=True)
        node.write_text('{}')
        self.assertIn('turn it on for switchboard-node, then try again.', self.sb.blind_guidance(home / 'Documents'))

    def test_claude_codes_own_words_are_treated_the_same(self):
        jid = self.job({'verb': 'start', 'folder': 'proj', 'prompt': 'hello'})
        for n in (1, 2):
            self.drain(runner=self.runner(rc=1, out=EPERM))
            self.assertIsNone(self.result(jid), 'not a job error')
            self.assertEqual(self.waiting(jid)['blind'], n)
        self.assertEqual(self.sb._jget(self.q() / '.blind')['pid'], os.getpid())
        self.drain(runner=self.runner(rc=1, out=EPERM))
        r = self.result(jid)
        self.assertEqual(r['state'], 'error')
        self.assertIn("macOS isn't letting Switchboard into", r['error'])
        self.assertNotIn('EPERM', r['error'])
        self.assertNotIn('current directory', r['error'])

    def test_what_counts_as_those_words(self):
        for said in (EPERM, 'Error: EPERM: operation not permitted, uv_cwd', 'getcwd: Operation not permitted',
                     'Can' + chr(0x2019) + 't read the current directory'):
            self.assertTrue(self.sb.blind_text(said), said)
        for said in ('', None, 'Workspace not trusted', 'EPERM: operation not permitted, open settings.json', 'unknown flag --cwd'):
            self.assertFalse(self.sb.blind_text(said), said)

    def test_a_folder_that_is_missing_is_not_blindness(self):
        self.assertTrue(self.real_can_read(str(self.tmp / 'not-there')))
        self.assertTrue(self.real_can_read(self.proj))
        with mock.patch.object(self.sb.os, 'scandir', side_effect=PermissionError(1, 'Operation not permitted')):
            self.assertFalse(self.real_can_read(self.proj))

    def test_elsewhere_nothing_changes(self):
        self.sb.IS_MAC = False
        jid = self.job({'verb': 'start', 'folder': 'proj', 'prompt': 'hello'})
        self.dark.add(self.proj)
        self.drain(runner=self.runner(rc=1, out=EPERM))
        self.assertEqual(len(self.launched), 1)
        self.assertEqual(self.result(jid), dict(self.result(jid), state='error', error=EPERM))
        self.assertFalse((self.q() / '.blind').exists())

    def test_a_summary_only_job_needs_no_folder(self):
        self.transcript(SID_A, self.proj, NOW - 60)
        self.sb.rpc({'verb': 'list'}, NOW, agents=[])
        jid = self.job({'verb': 'handoff', 'sid': SID_A})
        self.dark.add(self.proj)
        self.drain()
        self.assertEqual(self.result(jid)['state'], 'done')


class HeldMessageTest(SightBase):
    def setUp(self):
        super().setUp()
        self.transcript(SID_A, self.proj, NOW - 60)
        self.sb.rpc({'verb': 'list'}, NOW, agents=[])

    def test_what_the_user_typed_survives_a_hand_back(self):
        jid = self.job({'verb': 'fresh', 'sid': SID_A, 'held': 'send the essay'})
        self.dark.add(self.proj)
        self.drain()
        self.assertEqual(self.waiting(jid)['held'], 'send the essay')
        self.dark.clear()
        self.drain()
        self.assertEqual(self.result(jid)['state'], 'done')
        self.assertIn('send the essay', self.launched[0]['argv'][-1])

    def test_a_message_the_guard_held_is_still_there_after_a_hand_back_and_after_the_failure(self):
        self.sb.held_set(SID_A, 'fix the lights', NOW)
        jid = self.job({'verb': 'fresh', 'sid': SID_A})
        for _ in range(3):
            self.drain(runner=self.runner(rc=1, out=EPERM))
        self.assertEqual(self.result(jid)['state'], 'error')
        self.assertEqual(self.sb.held_get(SID_A)['prompt'], 'fix the lights')

    def test_a_message_that_came_with_the_job_is_held_when_the_job_fails_for_privacy(self):
        jid = self.job({'verb': 'fresh', 'sid': SID_A, 'held': 'send the essay'})
        self.dark.add(self.proj)
        for _ in range(3):
            self.drain()
        self.assertIn("macOS isn't letting", self.result(jid)['error'])
        self.assertEqual(self.sb.held_get(SID_A)['prompt'], 'send the essay')
        self.dark.clear()
        self.job({'verb': 'fresh', 'sid': SID_A})  # the next try, with no message of its own
        self.drain()
        self.assertIn('send the essay', self.launched[0]['argv'][-1])


class DaemonTest(SightBase):
    def daemon(self, drain, ticks=1, worker=None):
        """Run the resident launcher with `drain` as its queue run; it ends by itself or after `ticks` idle seconds."""
        me = self.tmp / 'sb_copy.py'
        me.write_text('x')
        slept = []

        def sleep(_):
            slept.append(1)
            if len(slept) >= ticks:
                os.utime(me, (1, 1))
        with mock.patch.object(self.sb, 'launch_queue', drain), mock.patch.object(self.sb, 'ask_worker', worker or mock.Mock()):
            self.assertEqual(self.sb.launcher_daemon(me=me, sleep=sleep), 0)
        return slept

    def test_idle_exit_removes_own_beat_on_each_platform_path(self):
        for mac, win in ((True, False), (False, True), (False, False)):
            with self.subTest(mac=mac, win=win), mock.patch.object(self.sb, 'IS_MAC', mac), mock.patch.object(self.sb, 'IS_WIN', win):
                clock = [0.]
                def drain():
                    clock[0] += self.sb.LAUNCHER_IDLE_S // 2
                with mock.patch.object(self.sb.time, 'monotonic', lambda: clock[0]):
                    self.assertEqual(self.daemon(drain, ticks=4), [1])
                self.assertFalse((self.q() / '.launcher').exists())

    def test_pending_question_keeps_the_same_launcher_until_clear(self):
        asks = self.q().parent / 'test-asks'
        asks.mkdir()
        question = asks / '012345abcdef.json'
        question.write_text('{}')
        clock = [0.]
        beats = []

        def drain():
            beats.append(self.sb._jget(self.q() / '.launcher')['pid'])
            clock[0] += self.sb.LAUNCHER_IDLE_S + 1
            if len(beats) == 3:
                question.unlink()

        with mock.patch.object(self.sb, '_asks_dir', return_value=asks), \
                mock.patch.object(self.sb.time, 'monotonic', lambda: clock[0]):
            self.daemon(drain, ticks=5)
        self.assertEqual(beats, [os.getpid()] * 3)

    def test_voice_question_counts_as_work_but_its_result_does_not(self):
        asks = self.sb._asks_dir()
        question = asks / '012345abcdef.voice'
        question.write_text('{}')
        clock = [0.]

        def drain():
            if clock[0]:
                question.rename(asks / '012345abcdef.result.json')
            clock[0] += self.sb.LAUNCHER_IDLE_S + 1

        with mock.patch.object(self.sb.time, 'monotonic', lambda: clock[0]):
            self.assertEqual(self.daemon(drain, ticks=3), [1])

    def test_expired_question_left_by_failed_cleanup_does_not_keep_launcher_alive(self):
        old = self.sb._asks_dir() / '012345abcdef.voice'
        old.write_text('{}')
        os.utime(old, (1, 1))
        clock = [0.]

        def drain():
            clock[0] += self.sb.LAUNCHER_IDLE_S + 1

        with mock.patch.object(self.sb.time, 'monotonic', lambda: clock[0]):
            self.assertEqual(self.daemon(drain, ticks=3), [])
        self.assertTrue(old.exists())

    def test_unreadable_question_directory_does_not_keep_idle_launcher_alive(self):
        clock = [0.]

        def drain():
            clock[0] += self.sb.LAUNCHER_IDLE_S + 1

        with mock.patch.object(self.sb, '_asks_dir', side_effect=OSError), \
                mock.patch.object(self.sb.time, 'monotonic', lambda: clock[0]):
            self.assertEqual(self.daemon(drain, ticks=3), [])

    def test_claimed_question_keeps_launcher_alive_until_answered(self):
        sb = self.sb
        question = sb._asks_dir() / '012345abcdef.json'
        sb._jput(question, {'prompt': 'p', 'system': 's', 'created': time.time()})
        started, finish, answered = threading.Event(), threading.Event(), threading.Event()
        clock, drains = [0.], []
        run_worker = sb.ask_worker

        def ask(prompt, system):
            started.set()
            finish.wait(5)
            return 'ok'

        def worker(stop, **kwargs):
            def wait(delay):
                if finish.is_set() and not kwargs.get('busy'):
                    answered.set()
                return stop.wait(0.01)
            run_worker(stop, ask=ask, wait=wait, **kwargs)

        def drain():
            self.assertTrue(started.wait(3))
            self.assertFalse(question.exists())
            drains.append(True)
            if len(drains) == 2:
                finish.set()
                self.assertTrue(answered.wait(3))
            clock[0] += sb.LAUNCHER_IDLE_S + 1

        try:
            with mock.patch.object(sb.time, 'monotonic', lambda: clock[0]):
                self.daemon(drain, ticks=4, worker=worker)
        finally:
            finish.set()
        self.assertEqual(len(drains), 2)

    def test_without_an_idle_restart_do_not_retire_the_launcher(self):
        original = self.sb.launcher_daemon
        with mock.patch.object(self.sb, 'launcher_daemon',
                               side_effect=lambda **kw: original(idle_s=0, **kw)):
            self.assertEqual(len(self.daemon(lambda: None, ticks=4)), 4)

    def test_it_leaves_at_once_after_handing_a_job_back(self):
        jid = self.job({'verb': 'start', 'folder': 'proj', 'prompt': 'hello'})
        self.dark.add(self.proj)
        drains = []
        real = self.sb.launch_queue
        slept = self.daemon(lambda: drains.append(1) or real(runner=self.runner(), find_url=lambda bg: None, now=NOW + 5,
                                                             make_handoff=lambda tp, sid: None, live=lambda bg: 'ready'), ticks=5)
        self.assertEqual((drains, slept), ([1], []), 'no second drain, no waiting around')
        self.assertFalse((self.q() / '.launcher').exists(), 'its beat is gone, so a replacement can start')
        self.assertEqual(self.waiting(jid)['blind'], 1)
        self.assertIn(f'launcher {os.getpid()} cannot read {self.proj}', self.log_text())
        self.assertIn('handed back (1 of 2)', self.log_text())

    def test_the_beat_says_whether_it_can_see_the_claude_folder(self):
        seen = []
        self.daemon(lambda: seen.append(self.sb._jget(self.q() / '.launcher')))
        self.assertIs(seen[0]['sees'], True)
        self.dark.add(str(self.sb.machine_root()))
        seen.clear()
        self.daemon(lambda: seen.append(self.sb._jget(self.q() / '.launcher')))
        self.assertIs(seen[0]['sees'], False)

    def test_one_that_cannot_read_the_folder_either_does_not_start(self):
        self.sb._jput(self.q() / '.blind', {'pid': 999999, 'folder': self.proj, 'ts': time.time()})
        self.dark.add(self.proj)
        slept = self.daemon(lambda: self.fail('it took jobs'))
        self.assertEqual(slept, [])
        self.assertFalse((self.q() / '.launcher').exists())
        self.assertTrue((self.q() / '.blind').exists())

    def test_one_that_can_read_it_starts_and_clears_the_mark(self):
        self.sb._jput(self.q() / '.blind', {'pid': 999999, 'folder': self.proj, 'ts': time.time()})
        self.sb._jput(self.q() / '.retire', {'pid': 999999, 'ts': time.time()})
        drains = []
        self.daemon(lambda: drains.append(1))
        self.assertTrue(drains)
        self.assertFalse((self.q() / '.blind').exists())
        self.assertFalse((self.q() / '.retire').exists())

    def test_an_old_mark_keeps_nobody_out(self):
        self.sb._jput(self.q() / '.blind', {'pid': 999999, 'folder': self.proj, 'ts': time.time() - 3600})
        self.dark.add(self.proj)
        drains = []
        self.daemon(lambda: drains.append(1))
        self.assertTrue(drains)

    def test_asked_to_leave_it_goes_between_jobs_never_in_the_middle(self):
        drains = []

        def drain():  # the ask arrives while it is at work: the drain is finished first
            drains.append(1)
            self.sb._jput(self.q() / '.retire', {'pid': os.getpid(), 'ts': time.time()})
        slept = self.daemon(drain, ticks=5)
        self.assertEqual((drains, len(slept)), ([1], 1))
        self.assertFalse((self.q() / '.launcher').exists())
        self.assertIn('leaves', self.log_text())


class NodeHelperTest(SightBase):
    def test_hand_back_between_queue_and_claim_reads(self):
        jid = 'abcd123456ef'
        path = self.q() / (jid + '.json')
        get = self.sb._jget
        def read(p):
            if p == path and not p.exists():
                self.sb._jput(path, {'created': time.time()})
                return None
            return get(p)
        with mock.patch.object(self.sb, '_jget', read), mock.patch.object(self.sb, 'tend_launcher', return_value=True):
            self.assertEqual(self.sb.rpc_jobs('job', {'id': jid}, time.time(), None)['state'], 'queued')

    def test_lone_claim_needs_recovery_not_a_second_launch(self):
        jid = '123456abcdef'
        claim = self.q() / (jid + '.claimed')
        self.sb._jput(claim, {'created': time.time()})
        with self.node():
            result = self.sb.rpc_jobs('job', {'id': jid}, time.time(), None)
            self.assertEqual(result['state'], 'queued')
            self.assertEqual(self.spawned, [1])
        with mock.patch.object(self.sb, '_run_job') as launch:
            self.sb.launch_queue()
            launch.assert_not_called()
        self.assertEqual(self.result(jid)['state'], 'error')
        self.assertFalse(claim.exists())
        self.assertFalse((self.q() / (jid + '.json')).exists())

    def beat(self, **kw):
        self.sb._jput(self.q() / '.launcher', dict({'pid': os.getpid(), 'ts': time.time()}, **kw))

    def test_it_starts_a_launcher_when_a_job_waits_and_none_is_alive(self):
        jid = self.job({'verb': 'start', 'folder': 'proj', 'prompt': 'hello'})
        with self.node():
            self.sb.rpc({'verb': 'list'}, NOW, agents=[])
            self.assertEqual(self.spawned, [1])
            self.sb.rpc({'verb': 'list'}, NOW, agents=[])
            self.assertEqual(self.sb.rpc({'verb': 'job', 'id': jid}, NOW + 6, agents=[])['state'], 'queued')
            self.assertEqual(self.spawned, [1], 'a storm of polls starts one')
        self.assertIn("launcher started by the node's helper", self.log_text())

    def test_a_job_status_request_starts_one_too(self):
        jid = self.job({'verb': 'start', 'folder': 'proj', 'prompt': 'hello'})
        with self.node():
            self.assertEqual(self.sb.rpc({'verb': 'job', 'id': jid}, NOW + 6, agents=[])['state'], 'queued')
        self.assertEqual(self.spawned, [1])

    def test_never_under_ssh(self):
        jid = self.job({'verb': 'start', 'folder': 'proj', 'prompt': 'hello'})
        with self.node(ssh=True):
            self.sb.rpc({'verb': 'list'}, NOW, agents=[])
            self.sb.rpc({'verb': 'job', 'id': jid}, NOW + 6, agents=[])
            self.assertFalse(self.sb.tend_launcher())
        self.assertEqual(self.spawned, [])

    def test_under_ssh_a_handed_back_job_asks_claude_code_for_a_launcher_again_once(self):
        jid = self.job({'verb': 'start', 'folder': 'proj', 'prompt': 'hello'})
        self.dark.add(self.proj)
        self.drain()
        asked = len(self.triggered)
        with self.node(ssh=True):
            self.sb.rpc({'verb': 'job', 'id': jid}, NOW + 6, agents=[])
            self.sb.rpc({'verb': 'job', 'id': jid}, NOW + 7, agents=[])
        self.assertEqual((len(self.triggered) - asked, self.spawned), (1, []))

    def test_nothing_waits_nothing_is_started(self):
        with self.node():
            self.sb.rpc({'verb': 'list'}, NOW, agents=[])
        self.assertEqual(self.spawned, [])

    def test_no_launcher_when_a_live_one_is_there(self):
        self.job({'verb': 'start', 'folder': 'proj', 'prompt': 'hello'})
        self.beat(sees=True)
        with self.node():
            self.sb.rpc({'verb': 'list'}, NOW, agents=[])
        self.assertEqual(self.spawned, [])
        self.assertFalse((self.q() / '.retire').exists())

    def test_a_job_whose_folder_the_helper_cannot_read_is_left_to_wake(self):
        self.job({'verb': 'start', 'folder': 'proj', 'prompt': 'hello'})
        self.dark.add(self.proj)
        with self.node():
            self.assertFalse(self.sb.tend_launcher())
        self.assertEqual(self.spawned, [])

    def test_after_a_blind_launcher_the_helper_starts_the_one_that_runs_the_job(self):
        jid = self.job({'verb': 'start', 'folder': 'proj', 'prompt': 'hello'})
        self.dark.add(self.proj)
        self.drain()  # the launcher from a context that cannot see
        self.dark.clear()  # the node's helper can
        with self.node():
            self.assertEqual(self.sb.rpc({'verb': 'job', 'id': jid}, NOW + 6, agents=[])['state'], 'queued')
        self.assertEqual(self.spawned, [1])
        self.drain()
        self.assertEqual(self.sb.rpc({'verb': 'job', 'id': jid}, NOW + 7, agents=[])['state'], 'done')

    def test_when_the_helper_cannot_read_it_either_the_job_fails_with_what_to_do(self):
        jid = self.job({'verb': 'start', 'folder': 'proj', 'prompt': 'hello'})
        self.dark.add(self.proj)
        self.drain()
        with self.node():
            r = self.sb.rpc({'verb': 'job', 'id': jid}, NOW + 6, agents=[])
        self.assertEqual(r['state'], 'error')
        self.assertIn("macOS isn't letting Switchboard into", r['error'])
        self.assertEqual(self.spawned, [])
        self.assertFalse((self.q() / '.blind').exists(), 'any launcher may start again, for other folders')

    def test_with_no_node_a_handed_back_job_nobody_could_run_says_what_to_do(self):
        jid = self.job({'verb': 'start', 'folder': 'proj', 'prompt': 'hello'})
        self.dark.add(self.proj)
        self.drain()
        with self.node(ssh=True), mock.patch.object(self.sb, 'IS_WIN', False):
            self.assertEqual(self.sb.rpc({'verb': 'job', 'id': jid}, NOW + 60, agents=[])['state'], 'queued')
            r = self.sb.rpc({'verb': 'job', 'id': jid}, NOW + 90, agents=[])
        self.assertEqual(r['state'], 'error')
        self.assertIn("macOS isn't letting Switchboard into", r['error'])

    def test_an_idle_launcher_that_cannot_see_is_asked_to_leave_and_then_replaced(self):
        self.beat(sees=False)
        with self.node():
            self.sb.rpc({'verb': 'list'}, NOW, agents=[])
            self.assertEqual(self.sb._jget(self.q() / '.retire')['pid'], os.getpid())
            self.assertEqual(self.spawned, [], 'not while the old one is still there')
            self.sb.rpc({'verb': 'list'}, NOW, agents=[])
            (self.q() / '.launcher').unlink()  # it read the mark and left
            self.sb.rpc({'verb': 'list'}, NOW, agents=[])
        self.assertEqual(self.spawned, [1])
        self.assertIn('asked it to leave', self.log_text())

    def test_it_is_not_asked_to_leave_when_the_helper_cannot_see_either(self):
        self.beat(sees=False)
        self.dark.add(str(self.sb.machine_root()))
        with self.node():
            self.sb.rpc({'verb': 'list'}, NOW, agents=[])
        self.assertFalse((self.q() / '.retire').exists())

    def test_nor_over_ssh_nor_when_it_can_see(self):
        self.beat(sees=False)
        with self.node(ssh=True):
            self.sb.rpc({'verb': 'list'}, NOW, agents=[])
        self.beat(sees=True)
        with self.node():
            self.sb.rpc({'verb': 'list'}, NOW, agents=[])
        self.assertFalse((self.q() / '.retire').exists())

    def test_which_helper_this_is(self):
        self.assertTrue(self.sb.under_node({}))
        for k in SSH_VARS:
            self.assertFalse(self.sb.under_node({k: 'x'}), k)
        self.sb.IS_MAC = False
        self.assertFalse(self.sb.under_node({}))


class TriggerTest(test_jobs.RpcBase):
    """The real trigger_launcher (JobBase swaps it out)."""

    def run_trigger(self, ssh):
        self.sb.IS_MAC = True
        self.sb.can_read = lambda f: True
        spawned, detached = [], []
        self.sb._spawn_launcher = lambda: spawned.append(1)
        q = self.sb.paths_q()['queue']
        (q / 'aaaaaaaaaaaa.json').write_text(json.dumps({'verb': 'start', 'cwd': str(self.root / 'proj'), 'created': NOW}))
        with SightBase.node(self, ssh=ssh), mock.patch.object(self.sb, 'IS_WIN', False), \
                mock.patch.object(self.sb, '_detach', lambda argv: detached.append(argv[-1])):
            self.sb.trigger_launcher()
        return spawned, detached

    def test_queueing_under_the_node_starts_the_launcher_directly(self):
        self.assertEqual(self.run_trigger(ssh=False), ([1], []))

    def test_queueing_over_ssh_still_goes_through_wake(self):
        self.assertEqual(self.run_trigger(ssh=True), ([], ['wake']))


class SummaryTest(SightBase):
    def setUp(self):
        super().setUp()
        self.t = write_transcript(self.tmp, [dict(user('2026-10-10T10:00:00Z', 'Remember the plug powers the camera.'), cwd=self.proj),
                                             dict(assistant('2026-10-10T10:00:05Z', 'Noted.'), cwd=self.proj)])
        self.ran = []

    def claude(self, fail_in=()):
        def run(text, prompt, cwd=None, model='opus', timeout=600, meter=None):
            self.ran.append(cwd)
            if cwd in fail_in:
                raise RuntimeError(f'claude -p failed rc=1 err={EPERM!r} res=None')
            return '## Goal\nKeep the camera on.'
        self.sb.run_claude_opus = run

    def test_it_is_written_from_home_when_the_folder_cannot_be_read(self):
        self.claude()
        self.dark.add(self.proj)
        text = self.sb.generate_handoff(self.t, 'S1').read_text()
        self.assertEqual(self.ran, [str(Path.home())])
        self.assertIn('Keep the camera on.', text)

    def test_it_runs_in_the_chats_folder_when_that_can_be_read(self):
        self.claude()
        self.sb.generate_handoff(self.t, 'S1')
        self.assertEqual(self.ran, [self.proj])

    def test_claude_codes_refusal_of_the_folder_is_tried_once_more_from_home(self):
        self.claude(fail_in=(self.proj,))
        text = self.sb.generate_handoff(self.t, 'S1').read_text()
        self.assertEqual(self.ran, [self.proj, str(Path.home())])
        self.assertIn('Keep the camera on.', text)
        self.assertNotIn(self.sb.FALLBACK_MARK, text)

    def test_any_other_failure_still_leaves_the_fallback_note(self):
        def run(text, prompt, cwd=None, **kw):
            self.ran.append(cwd)
            raise RuntimeError('claude -p failed rc=1 err=\'not logged in\'')
        self.sb.run_claude_opus = run
        text = self.sb.generate_handoff(self.t, 'S1').read_text()
        self.assertEqual(self.ran, [self.proj])
        self.assertIn(self.sb.FALLBACK_MARK, text)


if __name__ == '__main__':
    unittest.main()
