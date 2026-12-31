"""A spoken conversation (#181): the agent is told that a message was spoken and what was heard of its last answer."""
import io
import json
import sys
import tempfile
import threading
import time
import unittest
from concurrent.futures import ThreadPoolExecutor
from email.message import Message
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]
sys.path[:0] = [str(ROOT / 'agent'), str(ROOT / 'server'), str(ROOT)]
import sb  # noqa: E402
import server as server_mod  # noqa: E402
import voice  # noqa: E402
from tests.test_jobs import JobBase  # noqa: E402
from tests.test_rpc import NOW, SID_A, SID_B  # noqa: E402

SID, OTHER = 'a1b2c3d4-0000-4000-8000-000000000001', 'a1b2c3d4-0000-4000-8000-000000000002'
TALK = 'c' * 32


class HttpError(Exception):
    def __init__(self, code, text):
        super().__init__(text)
        self.code = code


class Helper(unittest.TestCase):
    def setUp(self):
        d = tempfile.TemporaryDirectory()
        self.addCleanup(d.cleanup)
        self.dir = Path(d.name)
        p = mock.patch.object(sb, 'paths', return_value={'state': self.dir})
        p.start()
        self.addCleanup(p.stop)
        self.now = time.time()

    def rpc(self, op, now=None, **kw):
        if op == 'next':
            kw.setdefault('message_id', 'message1')
        return sb.rpc_voice_mode(dict({'sid': SID, 'id': TALK, 'op': op}, **kw), now or self.now)

    def note(self, prompt, sid=SID, after=0, mid="message1"):
        return sb.talk_note(sid, prompt, self.now + after, mid=mid)

    def test_only_while_the_conversation_is_open(self):
        self.assertEqual(self.note('Hi'), '')
        self.assertTrue(self.rpc('on')['hidden'])
        self.assertIn('out loud', self.note('Hi'))
        self.assertEqual(self.note('Hi', sid=OTHER), '')
        self.assertEqual(self.note('Hi', after=sb.TALK_LEASE + 1), '')
        self.rpc('off')
        self.assertEqual(self.note('Hi'), '')

    def test_an_older_conversation_never_ends_a_newer_one(self):
        self.rpc('on')
        self.rpc('off', id='d' * 32)
        self.assertTrue(self.note('Hi'))

    def test_turn_does_not_scan_other_chats(self):
        self.rpc('on')
        with mock.patch.object(Path, 'glob', side_effect=AssertionError('Unexpected sweep')):
            self.rpc('next', text='Go ahead', heard='The button', cut=True)
        self.assertIn('The button', self.note('Go ahead'))

    def test_short_result_keeps_caveat(self):
        self.rpc('on')
        note = self.note('Check the build')
        self.assertIn('One or two short sentences', note)
        self.assertIn('important caveat together', note)
        self.assertIn('Before the first tool call', note)

    def test_closed_lease_cannot_claim_an_interruption_was_stored(self):
        self.rpc('off')
        self.assertFalse(self.rpc('on')['hidden'])
        self.assertFalse(self.rpc('next', text='Change it')['hidden'])
        self.assertFalse(self.rpc('next', text='Change it', cut=True, heard='First')['hidden'])
        self.assertEqual(self.note('Change it'), '')

    def test_cut_off(self):
        self.rpc('next', text='No, the other one', heard='I changed the header and', cut=True)
        n = self.note('No,  the other one\n')
        self.assertIn('"I changed the header and"', n)
        self.assertNotIn('interrupted', self.note('Something else'))
        self.rpc('next', text='Wait', cut=True, message_id='message2')
        self.assertIn('heard none of it', self.note('Wait', mid='message2'))

    def test_interrupted_segment_reports_time_without_guessing_words(self):
        self.rpc('next', text='Wait', played_ms=210)
        note = self.note('Wait')
        self.assertIn('210 milliseconds', note)
        self.assertNotIn('heard none', note)
        self.assertNotIn('210 milliseconds', self.note('Wait'))
        for bad in (-1, 3.2, False, 'soon'):
            with self.assertRaises(ValueError):
                self.rpc('next', text='Wait', played_ms=bad)

    def test_five_minute_job_keeps_only_the_exact_interruption(self):
        heard = 'Start  ' + 'old words ' * 80 + 'the last word'
        self.rpc('next', text='No', heard=heard, played_ms=423)
        self.rpc('on', now=self.now + 299)
        self.assertNotIn('423 milliseconds', self.submit(SID, 'No', 300))
        note = sb.talk_note(SID, 'No', self.now + 300, mid='message1', terminal=False)
        self.assertIn(heard, note)
        self.assertIn('423 milliseconds', note)
        self.assertNotIn('423 milliseconds', self.note('No', after=301))
        self.rpc('next', text='No', heard='private', cut=True, message_id='message2')
        self.assertNotIn('private', self.note('No', after=sb.TALK_QUEUED + 1, mid='message2'))

    def test_delayed_claude_wake_and_codex_launch_keep_playback_position(self):
        self.rpc('next', text='Wait', played_ms=700)
        turn = sb._Turn(None)
        turn.start_wake(dict(verb='resume', sid=SID, voice_mid='message1'),
                        self.dir, 'Wait', self.now + 300)
        sb.talk_session(OTHER, self.dir, self.now + 301)
        self.assertIn('700 milliseconds', self.submit(OTHER, 'Wait', 302))
        self.rpc('next', text='Next', message_id='message2', played_ms=991)
        env = {}
        sb._talk_env(env, SID, 'message2')
        note = sb.talk_note(SID, 'Next', self.now + 310, launch=env['SB_VOICE_TURN'])
        self.assertIn('991 milliseconds', note)
        self.assertNotIn('700 milliseconds', note)

    def test_late_terminal_paste_cannot_take_a_previous_note(self):
        self.rpc('next', text='Wait', typed=True, played_ms=500)
        self.assertNotIn('500 milliseconds', self.submit(SID, 'Wait', sb.TALK_NEXT + 1))

    def wake(self, in_place=False, mid='message1'):
        self.rpc('next', text='yes', cut=True, heard='private', message_id=mid)
        turn = sb._Turn(None)
        turn.start_wake(dict(verb='resume', sid=SID, voice_mid=mid, in_place=in_place),
                        self.dir, 'yes', self.now)
        return turn

    def submit(self, sid, text='yes', after=2):
        return sb.talk_note(sid, text, self.now + after, claude=True)

    def test_in_place_without_session_start(self):
        self.wake(in_place=True)
        sb.talk_session(OTHER, self.dir, self.now + 1)
        self.assertEqual(self.submit(OTHER), '')
        self.assertIn('private', self.submit(SID))
        self.assertNotIn('private', self.submit(SID))

    def test_wrong_folder_and_earlier_chat(self):
        self.wake()
        sb.talk_session(OTHER, self.dir, self.now - 1)
        self.assertEqual(self.submit(OTHER), '')
        sb.talk_session(OTHER, self.dir / 'different', self.now + 1)
        self.assertEqual(self.submit(OTHER), '')
        sb.talk_session(OTHER, self.dir, self.now + 1)
        self.assertIn('private', self.submit(OTHER))

    def test_first_prompt_only_and_expiry(self):
        self.wake()
        sb.talk_session(OTHER, self.dir, self.now + 1)
        self.assertEqual(self.submit(OTHER, 'different'), '')
        self.assertEqual(self.submit(OTHER), '')
        self.wake()
        sb.talk_session(OTHER, self.dir, self.now + 1)
        self.assertEqual(self.submit(OTHER, after=sb.TALK_NEXT + 1), '')
        self.assertFalse((self.dir / 'talk-wakes.json').exists())

    def test_concurrent_candidates_claim_once(self):
        self.wake()
        with ThreadPoolExecutor(max_workers=2) as pool:
            list(pool.map(lambda sid: sb.talk_session(sid, self.dir, self.now + 1), [OTHER, SID_B]))
            answers = list(pool.map(self.submit, [OTHER, SID_B]))
        self.assertEqual(sum('private' in a for a in answers), 1)
        self.assertEqual(answers.count(''), 1)

    def test_ambiguous_wakes_omit_detail(self):
        self.wake()
        self.wake(mid='message2')
        sb.talk_session(OTHER, self.dir, self.now + 1)
        self.assertEqual(self.submit(OTHER), '')

    def test_codex_env_stays_on_source(self):
        self.rpc('next', text='yes', cut=True, heard='private')
        env = {}
        sb._talk_env(env, SID, 'message1')
        self.assertEqual(sb.talk_note(OTHER, 'yes', launch=env['SB_VOICE_TURN']), '')
        self.assertIn('private', sb.talk_note(SID, 'yes', launch=env['SB_VOICE_TURN']))

    def test_typed_once_in_this_chat_only(self):
        self.rpc('next', typed=True, text='yes', cut=True, heard='private')
        self.assertEqual(self.submit(OTHER), '')
        self.assertNotIn('private', sb.talk_note(SID, 'yes', self.now, terminal=False))
        self.assertIn('private', self.submit(SID))
        self.assertNotIn('private', self.submit(SID))

    def test_a_message_the_server_types_is_still_a_spoken_one(self):
        self.rpc('next', text='yes', cut=True, heard='private')
        with mock.patch.object(sb, '_busy_send', return_value='sent') as send:
            for _ in range(2):  # the server may ask again
                got = sb.rpc(dict(verb='busy_send', sid=SID, text='yes', voice_mid='message1'), self.now, agents=[])
        self.assertEqual((got['delivery'], send.call_count), ('sent', 2))
        self.assertIn('private', self.submit(SID))
        self.assertNotIn('private', self.submit(SID))

    def test_a_refused_typed_message_keeps_its_note_for_the_restart(self):
        self.rpc('next', text='yes', cut=True, heard='private')
        with mock.patch.object(sb, '_busy_send', return_value='later'):
            sb.rpc(dict(verb='busy_send', sid=SID, text='yes', voice_mid='message1'), self.now, agents=[])
        self.assertIn('private', self.note('yes'))

    def test_new_turn_retires_typed_only_in_its_conversation(self):
        self.rpc('next', typed=True, text='wait', cut=True, heard='first')
        self.rpc('next', typed=True, text='yes', cut=True, heard='second', message_id='message2', id='d' * 32)
        self.rpc('next', text='wait', cut=True, heard='third', message_id='message3')
        self.assertEqual(self.submit(SID, 'wait'), sb.TALK_SAY)
        self.assertIn('second', self.submit(SID))
        self.assertIn('third', self.note('wait', mid='message3'))

    def test_typed_at_window_boundary(self):
        self.rpc('next', typed=True, text='yes', cut=True, heard='last')
        self.assertIn('last', self.submit(SID, after=sb.TALK_NEXT))

    def test_newest_typed_match_and_expiry(self):
        self.rpc('next', typed=True, text='yes', cut=True, heard='first')
        self.rpc('next', now=self.now + 1, typed=True, text='yes', cut=True, heard='second',
                 message_id='message2', id='d' * 32)
        self.assertIn('second', self.submit(SID))
        self.assertEqual(self.submit(SID, after=sb.TALK_NEXT + 2), '')

    def test_codex_terminal_after_initial_turn(self):
        env = {}
        sb._talk_env(env, SID, 'message1')
        self.rpc('next', text='start', more=True)
        sb.talk_note(SID, 'start', self.now, launch=env['SB_VOICE_TURN'])
        self.rpc('next', typed=True, text='yes', cut=True, heard='second', message_id='message2')
        self.assertIn('second', sb.talk_note(SID, 'yes', self.now, launch=env['SB_VOICE_TURN']))

    def test_same_words_only_their_own_turn_once(self):
        self.rpc('next', text='yes', cut=True, heard='private')
        self.assertNotIn('private', self.note('yes', mid=None))
        self.assertNotIn('private', self.note('yes', mid='message2'))
        self.assertIn('private', self.note('yes'))
        self.rpc('next', text='yes', cut=True, heard='private')
        self.assertNotIn('private', self.note('yes'))

    def test_close_and_late_open_preserve_new_turn(self):
        self.rpc('on')
        self.rpc('next', id='d' * 32, text='yes', cut=True, heard='new')
        self.rpc('off')
        self.rpc('on')
        self.assertIn('new', self.note('yes'))
        self.rpc('off', id='d' * 32)
        self.assertEqual(self.note('hi'), '')

    def test_close_leaves_sent_turn_for_hook(self):
        self.rpc('next', text='yes', more=True)
        self.rpc('off')
        self.assertIn('had not finished', self.note('yes'))

    def test_two_messages_keep_their_own_notes(self):
        self.rpc('next', text='One', heard='first part', cut=True)
        self.rpc('next', text='Two', more=True, message_id='message2')
        self.assertIn('first part', self.note('One'))
        self.assertNotIn('first part', self.note('Two', mid='message2'))

    def test_blocked_hook_retires_the_hint(self):
        self.rpc('next', text='again', cut=True, heard='private')
        env = {}
        sb._talk_env(env, SID, 'message1')
        with mock.patch.dict(sb.os.environ, env):
            sb.os.environ.pop('SB_INTERNAL', None)
            block = {'decision': 'block'}
            self.assertIs(sb.talk_tell(block, SID, 'again'), block)
            self.assertNotIn('private', str(sb.talk_tell(None, SID, 'again')))

    def test_hook_answers(self):
        self.rpc('on')
        with mock.patch.dict(sb.os.environ):
            sb.os.environ.pop('SB_INTERNAL', None)
            out = sb.talk_tell(None, SID, 'Hi')
            self.assertIn('out loud', out['hookSpecificOutput']['additionalContext'])
            both = sb.talk_tell(sb.add_context(None, 'UserPromptSubmit', 'First.'), SID, 'Hi')
            self.assertTrue(both['hookSpecificOutput']['additionalContext'].startswith('First.'))
            block = {'decision': 'block', 'reason': 'x'}
            self.assertIs(sb.talk_tell(block, SID, 'Hi'), block)
            with mock.patch.object(sb, 'talk_note', side_effect=RuntimeError('private')), mock.patch.object(sb, 'log') as logged:
                self.assertIsNone(sb.talk_tell(None, SID, 'Hi'))
                self.assertNotIn('private', str(logged.call_args))

    def test_damaged_file_and_bad_input(self):
        self.rpc('on')
        sb._talk_file(SID).write_text('{', encoding='utf-8')
        self.assertIsInstance(self.note('Hi'), str)
        for bad in ({'op': 'maybe'}, {'op': 'next'}, {'op': 'next', 'text': ' '}, {'op': 'on', 'id': '../x'}, {'op': 'on', 'sid': '../x'}):
            with self.assertRaises(ValueError):
                self.rpc(**{'op': 'on', **bad})

    def test_nothing_spoken_is_written_down_but_what_was_heard(self):
        self.rpc('next', text='my own words')
        self.assertNotIn('my own words', sb._talk_file(SID).read_text(encoding='utf-8'))


class ClaudeWake(JobBase):
    def setUp(self):
        super().setUp()
        self.folder = str(self.root / 'proj')
        self.transcript(SID_A, self.folder, NOW - 60)
        self.sb.rpc_voice_mode(dict(sid=SID_A, op='next', id=TALK, message_id='message1',
                                    text='yes', cut=True, heard='private'), max(NOW, time.time()))
        self.jid = self.job(dict(verb='resume', sid=SID_A, relaunch=True, message=True,
                                 prompt='yes', voice_mid='message1'))

    def hook(self, event, sid, prompt=''):
        inp = dict(hook_event_name=event, session_id=sid, cwd=self.folder, source='resume', prompt=prompt)
        with mock.patch.multiple(self.sb, gate_moved=mock.DEFAULT, budget_gate=lambda *a: (None, None),
                                 _handle_hook=lambda *a: None, stop_note_hook=lambda out, *a: out,
                                 tools_catalog=lambda *a: None,
                                 session_tools=lambda *a: None, shared_context=lambda *a: None):
            return str(self.sb.handle_hook(inp, max(NOW + 6, time.time()), None))

    def test_early_hooks_and_lease_on_next_prompt(self):
        seen = []

        def runner(argv, cwd, env):
            self.hook('SessionStart', SID_B)
            seen.append(self.hook('UserPromptSubmit', SID_B, 'yes'))
            return self.runner()(argv, cwd, env)
        self.drain(runner=runner)
        self.assertEqual(len(seen), 1)
        self.assertIn('private', seen[0])
        self.assertIn('out loud', seen[0])
        later = self.hook('UserPromptSubmit', SID_B, 'yes')
        self.assertIn('out loud', later)
        self.assertNotIn('private', later)

    def test_failed_launch_leaves_no_claim(self):
        self.drain(runner=self.runner(rc=1, out='refused'))
        self.assertTrue(self.launched)
        self.hook('SessionStart', SID_B)
        self.assertEqual(self.hook('UserPromptSubmit', SID_B, 'yes'), 'None')

    def test_dead_first_attempt_rearms_same_turn(self):
        seen = []

        def runner(argv, cwd, env):
            sid = OTHER if not seen else SID_B
            self.hook('SessionStart', sid)
            seen.append(self.hook('UserPromptSubmit', sid, 'yes'))
            return self.runner()(argv, cwd, env)

        with mock.patch.object(self.sb, 'end_bg'):
            self.drain(runner=runner, live=lambda bg: 'dead' if len(seen) == 1 else 'ready')
        self.assertEqual(len(seen), 2)
        self.assertTrue(all('private' in answer for answer in seen))


class Server(unittest.TestCase):
    def setUp(self):
        self.calls, self.files = [], []
        self.features = ['voice_mode', 'voice_turn']
        self.fleet = SimpleNamespace(state={'desk': {'features': self.features}})

    def _answerable(self, body, asleep_ok=False):
        return 'desk', body['sid']

    def _call(self, name, req, timeout=0):
        self.calls.append(req)
        return {'ok': True}

    def upload(self, query, data):
        self.files.append(data)
        return {'path': '/up/spoken-message.txt'}

    def ask(self, **kw):
        return voice.mode(self, dict({'machine': 'desk', 'sid': SID, 'id': TALK}, **kw), HttpError)

    def test_only_spoken_jobs_check_early_then_back_off(self):
        for spoken in (False, True):
            app = server_mod.App.__new__(server_mod.App)
            app._single_reads = {}
            app.jobs_lock, app.jobs, app._start_polls = threading.Lock(), {'job': {'kind': 'start'}}, {}
            app.poll_every, app.sleep, app._set = 5, mock.Mock(), mock.Mock()
            app.clock = mock.Mock(return_value=0)
            times = iter((0, 2, 21, 22))

            def read(name, req, timeout):
                app.clock.return_value = next(times)
                return {'state': 'done' if app.clock.return_value == 22 else 'running'}

            app._call = read
            self.assertEqual(app._watch('job', 'desk', 'inner', voice=spoken)['state'], 'done')
            self.assertEqual(app._start_polls, {})
            self.assertEqual(app.sleep.call_args_list, [mock.call(0.16 if spoken else 1), mock.call(1), mock.call(5)])

    def test_voice_preparation_needs_no_board_scan(self):
        app = mock.Mock()
        app._machine.return_value = 'desk'
        app.fleet.state = {'desk': {'features': ['answer', 'voice_turn']}}
        app.fleet.snapshot.side_effect = AssertionError('Unexpected board scan')
        app._answerable = lambda body, asleep_ok: server_mod.App._answerable(app, body, asleep_ok)
        app._call.return_value = {'ok': True, 'hidden': True}
        body = dict(machine='desk', sid=SID, id=TALK, op='next', text='Hello')
        self.assertEqual(voice.mode(app, body, HttpError)['send'], 'Hello')
        app.fleet.state['desk']['features'] = []
        with self.assertRaises(server_mod.HttpError):
            voice.mode(app, body, HttpError)

    def test_desktop_voice_rechecks_sleep_and_never_answers(self):
        app = mock.Mock()
        app.jobs_lock, app.overlay_lock, app.overlay = mock.MagicMock(), mock.MagicMock(), {}
        app._answerable.return_value = ('work', SID)
        app._goes_on.side_effect = lambda name, sid: (name, sid)
        app._sent_before.return_value = None
        app.fleet.state = {}
        for status in ('stopped', None, 'waiting'):
            app._session.return_value = ({}, {'status': status})
            with self.assertRaises(server_mod.HttpError) as error:
                server_mod.App.message(app, dict(machine='work', sid=SID, text='yes', id='d' * 32, voice=True, wake=False), 'app', '')
            self.assertEqual(error.exception.code, 409)
        app._session.return_value = ({}, {'status': 'busy', 'asks': [{'id': 'new'}]})
        with self.assertRaises(server_mod.HttpError) as error:
            server_mod.App.message(app, dict(machine='work', sid=SID, text='yes', id='d' * 32, voice=True, wake=True), 'app', '')
        self.assertEqual(error.exception.code, 409)
        app._answer_waiting.assert_not_called()
        app._submit.assert_not_called()
        app.relaunch_edit.assert_not_called()
        app._sent_before.return_value = {'ok': True, 'job': 'existing'}
        self.assertEqual(server_mod.App.message(app, dict(machine='work', sid=SID, text='yes', id='d' * 32, voice=True, wake=False),
                                                'app', '')['job'], 'existing')

    def test_open_next_and_close(self):
        self.assertEqual(self.ask(op='on'), {'ok': True, 'hidden': True})
        r = self.ask(op='next', text='Hello', heard='so', cut=True)
        self.assertEqual(r['send'], 'Hello')
        self.assertEqual((self.calls[-1]['text'], self.calls[-1]['heard'], self.calls[-1]['cut']), ('Hello', 'so', True))
        self.ask(op='off')
        self.assertEqual([c['op'] for c in self.calls], ['on', 'next', 'off'])

    def test_older_helper_cannot_describe_partial_playback(self):
        with mock.patch.object(self, '_call', return_value=dict(ok=True, hidden=True)) as send:
            result = self.ask(op='next', text='Wait', cut=True, played_ms=475, heard='Earlier words')
            self.assertEqual(result, dict(ok=True, send='Wait', hidden=False))
            send.assert_not_called()
            self.assertTrue(self.ask(op='next', text='Again', cut=True, heard='Earlier words')['hidden'])
            send.assert_called_once()

    def test_playback_position_is_optional_and_checked(self):
        self.features.append('voice_playback')
        reply = self.ask(op='next', text='Hi', played_ms=475, heard='Earlier words')
        self.assertFalse(reply['hidden'])
        self.assertTrue(self.calls[-1]['cut'])
        self.assertEqual(self.calls[-1]['played_ms'], 475)
        self.assertEqual(self.calls[-1]['heard'], 'Earlier words')
        self.ask(op='next', text='Hi')
        self.assertNotIn('played_ms', self.calls[-1])
        for bad in (-1, 1.5, True, '10'):
            with self.assertRaises(HttpError):
                self.ask(op='next', text='Hi', played_ms=bad)

    def test_typed_flag_reaches_helper(self):
        self.once = lambda rid, run, *args: run()
        self.ask(op='next', text='hello', typed=True, message_id='message1')
        self.assertIs(self.calls[-1]['typed'], True)
        self.assertEqual(self.calls[-1]['message_id'], 'message1')

    def test_an_hour_of_talking_arrives_whole(self):
        said = ' '.join(f'word{i}' for i in range(9000))
        r = self.ask(op='next', text=said)
        self.assertEqual(self.files, [said.encode()])
        self.assertLess(len(r['send']), 20_000)
        self.assertIn('/up/spoken-message.txt', r['send'])
        self.assertEqual(self.calls[-1]['text'], r['send'])

    def test_completed_upload_survives_lost_helper_response(self):
        said = 'start ' * 4000 + 'last'
        with mock.patch.object(self, '_call', side_effect=HttpError(502, 'offline')):
            result = self.ask(op='next', text=said)
            self.assertFalse(result['hidden'])
            self.assertIn('/up/spoken-message.txt', result['send'])
            self.assertEqual(self.files, [said.encode()])
            with self.assertRaises(HttpError):
                self.ask(op='on')
        with mock.patch.object(self, '_call', side_effect=HttpError(409, 'blocked')):
            with self.assertRaises(HttpError):
                self.ask(op='next', text=said)

    def test_helper_can_decline_hidden_context(self):
        with mock.patch.object(self, '_call', return_value=dict(ok=True, hidden=False)):
            self.assertEqual(self.ask(op='next', text='Again'), dict(ok=True, send='Again', hidden=False))

    def test_an_older_computer(self):
        self.features.remove('voice_turn')
        self.assertEqual(self.ask(op='next', text='Hello'), {'ok': True, 'hidden': False, 'send': 'Hello'})
        self.assertFalse(self.calls)

    def test_person_only_before_upload(self):
        app = object.__new__(server_mod.App)
        app._answerable = mock.Mock(side_effect=AssertionError)
        for sender in ({'by': 'chat'}, {'from': {'sid': OTHER}}):
            with self.assertRaises(server_mod.HttpError) as e:
                app.post('/api/voice_mode', dict(sender, op='next', text='x' * 20001), 'SwitchboardApp')
            self.assertEqual(e.exception.code, 403)

    def test_multibyte_http_limit_is_route_specific(self):
        app = mock.Mock()
        app.once.side_effect = lambda rid, run, *args: run()
        app.trace.request.side_effect = lambda path, tap, run: run()
        handler = server_mod.make_handler(app)
        h = object.__new__(handler)
        data = json.dumps({'text': '字' * 350000}, ensure_ascii=False).encode()
        h.headers = Message()
        for k, v in {'Content-Length': str(len(data)), 'Content-Type': 'application/json', 'X-Switchboard': '1'}.items():
            h.headers[k] = v
        h.client_address = None
        h.rfile = io.BytesIO(data)
        h._guarded = lambda run: run()
        h.path = '/api/voice_mode'
        h.do_POST()
        app.post.assert_called_once()
        h.path = '/api/message'
        with self.assertRaises(server_mod.HttpError) as e:
            h.do_POST()
        self.assertEqual(e.exception.code, 413)

    def test_bad_requests(self):
        for bad in ({'op': 'x'}, {'op': 'next'}, {'op': 'next', 'text': 'x' * 400_001}, {'op': 'on', 'id': 'x'}, {'op': 'on', 'heard': 3}):
            with self.assertRaises(HttpError):
                self.ask(**bad)
        json.dumps(self.calls)


if __name__ == '__main__':
    unittest.main()
