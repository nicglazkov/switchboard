"""A chat is stopped, removed, hidden or started again only on a certain answer (#294, #295). Claude Code is a fake
here: `claude agents` and `claude stop` answer what each test says."""
import json, unittest
from unittest import mock
from tests.test_jobs import JobBase
from tests.test_rpc import NOW, SID_A

BG = 'aaaaaaaa'


class StopBase(JobBase):
    def setUp(self):
        super().setUp()
        self.transcript(SID_A, str(self.root / 'proj'), NOW - 60)
        self.running = [{'sessionId': SID_A, 'kind': 'background', 'status': 'busy', 'id': BG, 'pid': 99}]
        self.confirms = False  # what `claude stop` does: it says "stopped" and the chat ends, or neither
        self.known = True      # whether `claude agents` answers

        def run(args, **kw):
            self.calls.append(args)
            if args[0] == 'agents':
                if not self.known:
                    raise RuntimeError('claude: command timed out')
                return json.dumps(self.running)
            if args[0] == 'stop' and self.confirms:
                self.running = [a for a in self.running if a['id'] != args[1]]
                return f'stopped {args[1]}\n'
            return 'could not reach the background service\n' if args[0] == 'stop' else ''
        self.sb.run_claude_cmd = run
        self.sb.rpc({'verb': 'list'}, NOW, agents=[])
        self.calls.clear()

    def ran(self, *verbs):
        return [c for c in self.calls if c[0] in verbs]

    def ask(self, req):
        r = self.sb.rpc(req, NOW)
        self.assertTrue(r['ok'], r)
        return r['job']

    def result(self, jid):
        return self.sb.rpc({'verb': 'job', 'id': jid}, NOW + 10)

    def state(self, name):
        return self.sb._jdict(self.sb.paths()['state'] / name)


class WaitTest(StopBase):
    """#294: a list that could not be read is not "it isn't up"."""

    def wait(self, answers):
        """wait_live on a clock of its own: every list takes 20 seconds, the last answer repeats."""
        clock, answers = [0.0], list(answers)

        def agents():
            clock[0] += 20
            return answers.pop(0) if len(answers) > 1 else answers[0]
        with mock.patch.object(self.sb, 'claude_agents', agents), mock.patch.object(self.sb.time, 'time', lambda: clock[0]):
            return self.sb.wait_live(BG, sleep=lambda s: clock.__setitem__(0, clock[0] + s))

    def test_a_list_that_is_never_known(self):
        self.assertEqual(self.wait([self.sb._NoAgents()]), 'unknown')

    def test_known_only_at_the_last_try(self):
        no = self.sb._NoAgents()
        self.assertEqual(self.wait([no, no, [{'id': BG, 'pid': 9, 'status': 'busy'}]]), 'ready')
        self.assertEqual(self.wait([no, no, []]), 'stuck')

    def test_an_early_look_does_not_count_once_the_list_goes_quiet(self):
        self.assertEqual(self.wait([[], self.sb._NoAgents()]), 'unknown')

    def test_another_account_that_does_not_answer_hides_nothing(self):
        part = self.sb._NoAgents([{'id': BG, 'kind': 'background', 'status': 'stopped', 'state': 'stopped'}])
        self.assertEqual(self.wait([part]), 'stuck', 'its own account answered: registered, never started')

    def test_a_chat_that_could_not_be_checked_is_left_alone(self):
        jid = self.ask({'verb': 'start', 'folder': 'proj', 'prompt': 'hi'})
        self.known = False
        self.drain(live=lambda bg: 'unknown')
        r = self.sb.rpc({'verb': 'job', 'id': jid}, NOW + 10, agents=[])
        self.assertEqual((r['state'], r['bg_id']), ('done', '3022c163'))
        self.assertIn("couldn't check", r['note'])
        self.assertEqual(len(self.launched), 1)
        self.assertEqual(self.ran('stop', 'rm'), [])

    def test_no_second_try_while_the_first_may_still_run(self):
        jid = self.ask({'verb': 'start', 'folder': 'proj', 'prompt': 'hi'})
        self.running = [{'id': '3022c163', 'kind': 'background', 'status': 'busy', 'pid': 7}]
        self.drain(live=lambda bg: 'stuck')
        r = self.result(jid)
        self.assertEqual(r['state'], 'error')
        self.assertIn('could not confirm', r['error'])
        self.assertEqual(len(self.launched), 1)
        self.assertEqual(self.ran('rm'), [])


class RelaunchTest(StopBase):
    def relaunch(self):
        self.sb.carry_set(SID_A, 'carry on', NOW)
        jid = self.ask({'verb': 'resume', 'sid': SID_A, 'relaunch': True})
        self.drain()
        return self.result(jid)

    def test_a_chat_that_did_not_stop_is_not_started_again(self):
        r = self.relaunch()
        self.assertEqual(r['state'], 'error')
        self.assertIn('was not relaunched', r['error'])
        self.assertEqual(self.launched, [])
        self.assertEqual(self.state('replaced.json'), {}, 'still on the board')
        self.assertEqual(self.sb.carry_take(SID_A, NOW + 20), 'carry on', 'the next try still has its message')

    def test_a_list_that_cannot_be_read_does_not_confirm_it(self):
        jid = self.ask({'verb': 'resume', 'sid': SID_A, 'relaunch': True})
        self.known = False
        self.drain()
        self.assertEqual(self.sb.rpc({'verb': 'job', 'id': jid}, NOW + 10, agents=[])['state'], 'error')
        self.assertEqual(self.launched, [])

    def test_a_chat_that_stopped_is(self):
        self.confirms = True
        self.assertEqual(self.relaunch()['state'], 'done')
        self.assertEqual(len(self.launched), 1)

    def test_a_chat_that_was_stopped_already_is(self):
        self.running = [{'sessionId': SID_A, 'kind': 'background', 'state': 'done', 'id': BG}]
        self.assertEqual(self.relaunch()['state'], 'done')


class OthersTest(StopBase):
    def test_summary_and_close_says_it_was_not_closed(self):
        jid = self.ask({'verb': 'handoff', 'sid': SID_A, 'close': True})
        with mock.patch.object(self.sb, 'log_event') as ev:
            self.drain()
        r = self.result(jid)
        self.assertEqual((r['state'], r['handoff']), ('error', True))
        self.assertIn('The summary is written, but the chat was not closed', r['error'])
        self.assertEqual([c for c in ev.call_args_list if c.args[0] == 'stop'], [])

    def test_start_fresh_keeps_an_old_chat_that_did_not_stop(self):
        self.running[0]['status'] = 'idle'
        jid = self.ask({'verb': 'fresh', 'sid': SID_A})
        self.drain()
        self.assertEqual(self.result(jid)['state'], 'done')
        self.assertEqual(self.state('replaced.json'), {}, 'it still runs, so it stays on the board')

    def test_the_hard_limit_says_which_chats_it_could_not_stop(self):
        with mock.patch.object(self.sb, 'log_event') as ev:
            r = self.sb.rpc({'verb': 'budget_stop'}, NOW)
        self.assertEqual((r['ok'], r['stopped']), (True, []))
        self.assertEqual([(f['sid'], f['bg_id']) for f in r['failed']], [(SID_A, BG)])
        self.assertIn('could not confirm', r['failed'][0]['error'])
        self.assertEqual(ev.call_args_list, [])

    def test_dismiss_hides_a_chat_only_once_it_stopped(self):
        r = self.sb.rpc({'verb': 'dismiss', 'sid': SID_A}, NOW)
        self.assertFalse(r['ok'])
        self.assertEqual(self.state('dismissed.json'), {})
        self.confirms = True
        self.assertTrue(self.sb.rpc({'verb': 'dismiss', 'sid': SID_A}, NOW)['ok'])
        self.assertIn(SID_A, self.state('dismissed.json'))

    def test_dismiss_hides_a_chat_that_was_stopped_already(self):
        self.running = [{'sessionId': SID_A, 'kind': 'background', 'state': 'done', 'id': BG}]
        self.assertTrue(self.sb.rpc({'verb': 'dismiss', 'sid': SID_A}, NOW)['ok'])
        self.assertIn(SID_A, self.state('dismissed.json'))


if __name__ == '__main__':
    unittest.main()
