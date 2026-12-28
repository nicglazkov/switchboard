"""Offline fixtures only. Never enter the app-server context or create a worker."""
import json
import queue
import sys
import tempfile
import time
import unittest
from pathlib import Path
from unittest.mock import Mock, patch

from tests.helpers import fresh_sb

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'server'))
from voice import VoicePlan  # noqa: E402


class PlanWire(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.sb = fresh_sb(tmp.name)
        with patch.object(self.sb, 'codex_exe', return_value='stand-in'):
            self.c = self.sb.PlanCodex()
        self.c.end = time.time() + 1
        self.c.lines = queue.Queue()
        self.sent = []
        self.c._send = self.respond
        self.account = 'chatgpt'

    def notify(self, method, **params):
        self.c.lines.put(json.dumps(dict(method='thread/realtime/' + method, params=dict(threadId='t', **params))))

    def respond(self, message):
        self.sent.append(message)
        method = message['method']
        if method == 'thread/realtime/start':
            self.notify('sdp', sdp='answer')
        reply = {'initialize': dict(userAgent='codex/0.179.0'), 'account/read': dict(account=dict(type=self.account)),
                 'thread/start': dict(thread=dict(id='t'))}.get(method, {})
        self.c.lines.put(json.dumps(dict(id=message['id'], result=reply)))

    def test_isolated_and_one_send_path(self):
        self.c.call('initialize', {})
        self.assertTrue(self.sent[0]['params']['capabilities']['experimentalApi'])
        self.assertEqual(self.c.open_voice('offer'), dict(ok=True, sdp='answer'))
        thread, start = [m['params'] for m in self.sent[-2:]]
        self.assertTrue(thread['ephemeral'] and thread['isolatedDynamicTools'])
        self.assertEqual(thread['dynamicTools'], [])
        self.assertEqual(thread['environments'], [])
        self.assertEqual(start['transport'], dict(type='webrtc', sdp='offer'))
        self.assertTrue(start['clientManagedHandoffs'])
        self.assertIn('no microphone input', start['prompt'])
        self.notify('transcript/delta', role='user', delta='Hel')
        self.notify('transcript/done', role='assistant', text='Discard')
        self.notify('transcript/done', role='user', text='Hello')
        self.c.command(dict(op='say', text='Reply'))
        poll = dict(op='poll', after=0)
        expected = [dict(seq=1, final=False, text='Hel'), dict(seq=2, final=True, text='Hello')]
        self.assertEqual(self.c.command(poll)['events'], expected)
        self.assertEqual(self.c.command(poll)['events'], expected)
        self.assertEqual(self.c.command(dict(op='poll', after=2))['events'], [])
        self.assertEqual(self.sent[-1]['method'], 'thread/realtime/appendSpeech')
        self.assertNotIn('turn/start', [m['method'] for m in self.sent])

    def test_api_key_and_tool_request_refused(self):
        self.account = 'apiKey'
        with self.assertRaises(ValueError):
            self.c.open_voice('offer')
        self.assertEqual(len(self.sent), 1)
        self.c.lines.put(json.dumps(dict(id=1, method='item/tool/call')))
        with self.assertRaises(ValueError):
            self.c.command(dict(op='renew'))
        self.assertEqual(len(self.sent), 1)

    def test_no_provider_error_leak(self):
        with patch.object(self.sb, 'voice_plan_rpc', side_effect=ValueError('private')):
            result = self.sb.rpc(dict(verb='voice_plan'), 0)
        self.assertFalse(result['ok'])
        self.assertNotIn('private', str(result))


class PlanLease(unittest.TestCase):
    def setUp(self):
        self.now = 0
        self.app = Mock()
        self.app._machine.return_value = 'desk'
        self.app._call.return_value = dict(ok=True, secret='hidden')
        self.plan = VoicePlan(self.app, ValueError, lambda: self.now)
        self.start = dict(machine='desk', sid='one', op='start', session='1'*32, confirmed=True, sdp='v=0')

    def post(self, origin='iPhone', **fields):
        return self.plan.post(dict(self.start, **fields), origin)

    def test_trial_cannot_be_upgraded_by_renewal(self):
        with self.assertRaises(ValueError):
            self.post(trial=1)
        self.app._call.assert_not_called()
        self.post(trial=True)
        self.now = 59
        with self.assertRaises(ValueError):
            self.post(op='renew', trial=False)
        self.now = 60
        with self.assertRaises(ValueError):
            self.post(op='poll', after=0)
        self.assertEqual(self.app._call.call_count, 1)
        self.post(session='2'*32, trial=False)
        self.now = 119
        self.post(session='2'*32, op='renew')
        self.assertEqual(self.app._call.call_count, 3)

    def test_owner_consent_and_expiry(self):
        for fields in [dict(origin='web'), dict(confirmed=False), dict(confirmed=1)]:
            with self.assertRaises(ValueError):
                self.post(**fields)
        self.app._call.assert_not_called()
        self.assertEqual(self.post(), dict(ok=True))
        for fields in [dict(session='2'*32), dict(op='end', sid='two'), dict(op='renew', session='3'*32)]:
            with self.assertRaises(ValueError):
                self.post(**fields)
        self.now = 59
        self.post(op='renew')
        self.now = 118
        self.post(op='poll', after=0)
        self.now = 119
        with self.assertRaises(ValueError):
            self.post(op='renew')
        self.post(session='2'*32)
        self.post(op='end', session='2'*32)
        self.post()

    def test_lost_renewal_can_have_extended_the_worker_lease(self):
        self.post()
        self.now = 58

        def losing_renewal(name, req, timeout):
            self.assertEqual(req['op'], 'renew')
            self.now = 60
            with self.assertRaises(ValueError):
                self.post(session='2'*32)
            raise TimeoutError()
        self.app._call.side_effect = losing_renewal
        with self.assertRaises(ValueError):
            self.post(op='renew')
        self.app._call.side_effect = None
        self.now = 61
        with self.assertRaises(ValueError):
            self.post(session='2'*32)
        self.assertEqual(self.app._call.call_count, 2)
        self.now = 120
        self.post(session='2'*32)

    def test_only_signaling_and_sanitized_errors(self):
        self.post(audio='never')
        req = self.app._call.call_args.args[1]
        self.assertEqual(set(req), {'verb', 'op', 'secret', 'sdp'})
        self.app._call.side_effect = RuntimeError('private')
        with self.assertRaises(ValueError) as caught:
            self.post(op='say', text='private')
        self.assertNotIn('private', str(caught.exception))
