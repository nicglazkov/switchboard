"""ACP queue and saved receipts. No agent processes are needed."""
import time
from unittest import mock

from tests.test_acp_chats import ChatBase


class KeeperDelivery(ChatBase):
    def test_old_keeper_still_accepts_direct_messages(self):
        sid = self.start('')
        self.sb.acp_set(sid, keeper=[1, 1, None])
        with mock.patch.object(self.sb, 'acp_running', return_value=True):
            with self.assertRaisesRegex(self.sb.RpcError, 'older helper'):
                self.sb.acp_say(sid, 'later', time.time(), wait_awake=True)
            self.sb.acp_say(sid, 'now', time.time())
        self.assertEqual([d for _, d in self.sb._acp_mail(sid)], [{'do': 'say', 'text': 'now'}])

    def test_only_current_keeper_recognizes_waiting_message(self):
        self.assertIn('acp_wait_awake', self.sb.AGENT_FEATURES)
        sid = self.start('')
        self.sb.acp_set(sid, awake='one', keeper=[1, 1, None])
        with mock.patch.object(self.sb, 'acp_running', return_value=True):
            self.sb.acp_say(sid, 'later', time.time(), wait_awake=True)
        [(p, d)] = self.sb._acp_mail(sid, 'say')
        self.assertNotEqual(self.sb._jget(p)['do'], 'say')
        self.assertEqual(d['awake'], 'one')
        keeper = self.sb.AcpKeeper(sid)
        keeper.c = mock.Mock(why=None)
        with mock.patch.object(keeper, 'go'), mock.patch.object(keeper, 'look', side_effect=[None, AssertionError('missed message')]), \
                mock.patch.object(keeper, 'send', side_effect=StopIteration) as send:
            with self.assertRaises(StopIteration):
                keeper.loop()
            send.assert_called_once_with(p, 'later', None)

    def test_locked_wait_is_settled_once_without_delaying_history(self):
        sid = self.start('')
        p = self.sb._acp_post(sid, 'say', 'later', awake='gone')
        unlink = type(p).unlink

        def locked(path, *args, **kwargs):
            if path == p:
                raise PermissionError
            return unlink(path, *args, **kwargs)

        with mock.patch.object(type(p), 'unlink', locked), \
                mock.patch.object(self.sb.time, 'sleep', side_effect=AssertionError('delayed History')):
            self.row(sid)
            self.row(sid)
        self.row(sid)
        self.assertFalse(p.exists())
        self.assertEqual(self.lines(sid).count('note: Not sent: later'), 1)

    def test_locked_expired_message_cannot_restart_or_delay_history(self):
        sid = self.start('')
        p = self.sb._acp_post(sid, 'say', 'expired')
        p = p.rename(p.with_name(f'{time.time_ns() - 100 * 10**9:020d}-aa.json'))
        unlink = type(p).unlink

        def locked(path, *args, **kwargs):
            if path == p:
                raise PermissionError
            return unlink(path, *args, **kwargs)

        with mock.patch.object(type(p), 'unlink', locked), mock.patch.object(self.sb, 'acp_spawn') as spawn, \
                mock.patch.object(self.sb.time, 'sleep', side_effect=AssertionError('delayed History')):
            for _ in range(2):
                self.assertNotEqual(self.row(sid)['status'], 'busy')
            spawn.assert_not_called()
            self.assertIn(p.name, self.sb._acp_sent(self.sb.acp_get(sid)))
        self.row(sid)
        self.assertFalse(p.exists())
        self.assertEqual(self.lines(sid).count('note: Not sent: expired'), 1)

    def test_two_locked_messages_are_not_replayed_by_another_keeper(self):
        sid = self.start('')
        keeper = self.sb.AcpKeeper(sid)
        with mock.patch.object(keeper, 'go') as go, mock.patch.object(self.sb, '_acp_take', return_value=None):
            for text in ('first', 'second'):
                keeper.send(self.sb._acp_post(sid, 'say', text), text)
            self.assertEqual(go.call_count, 2)
        # The previous helper reads only *.json and has no sent_more list.
        box = self.sb._acp_file(sid, 'in')
        self.assertFalse([p for p in box.glob('*.json') if self.sb._jget(p).get('do') == 'say'])
        self.sb.acp_set(sid, status='idle')
        self.assertFalse(self.sb.acp_busy(sid))
        with mock.patch.object(self.sb, 'acp_spawn') as spawn:
            self.sb._acp_let_go(sid, None)
            spawn.assert_not_called()
        with mock.patch.object(self.sb.AcpKeeper, 'run', side_effect=AssertionError('replayed')):
            self.assertEqual(self.sb.acp_run_main(sid), 0)

    def test_locked_message_waits_for_a_claim_before_sending(self):
        sid = self.start('')
        keeper = self.sb.AcpKeeper(sid)
        p = self.sb._acp_post(sid, 'say', 'once')
        with mock.patch.object(keeper, 'go') as go:
            with mock.patch.object(self.sb, '_acp_take', return_value=None), \
                    mock.patch.object(type(p), 'rename', side_effect=PermissionError):
                keeper.send(p, 'once')
            go.assert_not_called()
            self.assertNotIn(p.name, keeper.taken)
            self.assertTrue(p.exists())
            keeper.send(p, 'once')
            go.assert_called_once()
        self.assertFalse(p.exists())
        self.assertEqual(self.lines(sid).count('user: once'), 1)

    def test_waiting_message_at_keeper_exit_cannot_restart_chat(self):
        sid = self.start('')
        self.sb.acp_set(sid, awake='one', keeper=[1, 1, None])
        with mock.patch.object(self.sb, 'acp_running', return_value=True):
            self.sb.acp_say(sid, 'later', time.time(), wait_awake=True)
        self.sb.acp_set(sid, keeper=None)
        with mock.patch.object(self.sb, 'acp_spawn') as spawn:
            self.sb._acp_let_go(sid, None)
            spawn.assert_not_called()
        with mock.patch.object(self.sb.AcpKeeper, 'run', side_effect=AssertionError('woke chat')):
            self.assertEqual(self.sb.acp_run_main(sid), 0)
        self.assertIn('note: Not sent: later', self.lines(sid))

    def test_start_receipt_does_not_depend_on_reopening_record(self):
        with mock.patch.object(self.sb, 'acp_get', return_value=None):
            result = self.sb.acp_start(dict(agent='antigravity', folder='proj', prompt=''), time.time())
        self.assertTrue(self.ok('job', id=result['job'])['sid'])

    def test_keeper_lock_error_after_post_keeps_the_job_claim(self):
        sid = self.start('')
        rec = self.sb.acp_get(sid)
        req = dict(job='123456789abc', text='once')
        with mock.patch.object(self.sb, 'acp_running', side_effect=PermissionError()):
            for _ in range(2):
                self.assertEqual(self.sb.rpc_acp('say', req, time.time(), rec)['job'], req['job'])
        self.assertEqual(len(self.sb._acp_mail(sid, 'say')), 1)
