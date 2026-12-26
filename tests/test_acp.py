"""The client for agents that speak ACP, against tests/fake_acp.py. Nothing here starts a real agent."""
import json, os, subprocess, sys, threading, time, unittest
from pathlib import Path
from tempfile import mkdtemp
from unittest import mock
from tests.helpers import fresh_sb, until

FAKE = str(Path(__file__).with_name('fake_acp.py'))


class AcpBase(unittest.TestCase):
    def setUp(self):
        self.dir = Path(mkdtemp())
        self.sb = fresh_sb(self.dir / 'home')
        self.seen, self.asked, self.gone = [], [], []

    def client(self, be='', argv=None, **kw):
        env = dict(os.environ, FAKE_ACP_DIR=str(self.dir), FAKE_ACP_BE=be, PYTHONDONTWRITEBYTECODE='1')
        kw = dict({'on_update': lambda *a: self.seen.append(a), 'on_ask': self.asked.append, 'on_ask_gone': self.gone.append}, **kw)
        return self.sb.AcpClient(argv or [sys.executable, FAKE, 'acp'], self.dir, env=env, **kw)

    def said(self, replay=False):
        return [u['content']['text'] for _, u, r in self.seen if u['sessionUpdate'] == 'agent_message_chunk' and r is replay]

    def got(self):
        return [json.loads(x) for x in (self.dir / 'got.txt').read_text().splitlines()]

    def later(self, fn, *a):
        """fn on a thread, as a chat's turn runs. Returns what it gave, once it is asked for."""
        out = []

        def run():
            try:
                out.append(fn(*a))
            except Exception as e:
                out.append(e)
        t = threading.Thread(target=run, daemon=True)
        t.start()

        def result():
            t.join(20)
            self.assertFalse(t.is_alive(), 'it never came back')
            return out[0]
        return result


class ChatTest(AcpBase):
    def test_a_chat_from_start_to_end(self):
        with self.client() as c:
            s = c.new_session(self.dir)
            self.assertEqual(c.prompt(s, 'Hello\nthere'), 'end_turn')
            self.assertEqual(self.said(), ['You wrote: Hello\nthere'])
            c.close_session(s)
            c.close_session('gone')  # not there is closed too
        self.assertEqual(c.p.poll(), 0, 'it went by itself')
        first = self.got()[0]
        self.assertEqual((first['method'], first['params']['protocolVersion'], first['params']['clientCapabilities']),
                         ('initialize', 1, {'fs': {'readTextFile': False, 'writeTextFile': False}, 'terminal': False}))
        self.assertTrue(all(d['jsonrpc'] == '2.0' for d in self.got()))
        self.assertNotIn('authenticate', [d.get('method') for d in self.got()])

    def test_a_change_right_after_the_answer_counts(self):
        (self.dir / 'mode-bounce').touch()
        with self.client() as c:
            s, wait = c.new_session(self.dir), c._wait_for

            def slow(*a):  # the thread that asked goes on only after the change came in
                r = wait(*a)
                until(lambda: any(u['sessionUpdate'] == 'current_mode_update' for _, u, _ in self.seen), 'it came')
                return r
            with mock.patch.object(c, '_wait_for', slow):
                c.set_option(s, 'mode', 'default')
            self.assertEqual((c.choices(s, 'mode')[0], c.sets), ('auto', {}))

    def test_a_chat_goes_on_in_another_start_with_its_past_or_without(self):
        with self.client() as c:
            s = c.new_session(self.dir)
            c.prompt(s, 'one')
        self.seen.clear()
        with self.client() as c:
            c.load_session(s, self.dir)
            self.assertEqual((self.said(replay=True), self.said()), (['You wrote: one'], []))
            c.prompt(s, 'two')
            self.assertEqual(self.said(), ['You wrote: two'])
        self.seen.clear()
        with self.client() as c:
            c.resume_session(s, self.dir)
            self.assertEqual(self.seen, [])
            with self.assertRaises(self.sb.AcpError) as e:
                c.load_session('nope', self.dir)
            self.assertEqual(e.exception.code, -32002)

    def test_what_the_agent_did_not_offer_is_never_asked_for(self):
        with self.client('plain') as c:
            s = c.new_session(self.dir)
            for call in (lambda: c.load_session(s, self.dir), lambda: c.resume_session(s, self.dir), lambda: c.close_session(s)):
                self.assertRaises(RuntimeError, call)
        self.assertEqual([d['method'] for d in self.got()], ['initialize', 'session/new'])

    def test_one_message_at_a_time_and_one_agent_can_hold_two_chats(self):
        with self.client() as c:
            a, b = c.new_session(self.dir), c.new_session(self.dir)
            busy = self.later(c.prompt, a, 'work')
            until(lambda: self.seen)
            with self.assertRaisesRegex(RuntimeError, 'still working'):
                c.prompt(a, 'more')
            self.assertEqual(c.prompt(b, 'hi'), 'end_turn')
            c.cancel(a)
            self.assertEqual(busy(), 'cancelled')
            self.assertEqual(c.prompt(a, 'again'), 'end_turn', 'and the next message goes in')

    def test_signed_out_says_so_and_nothing_signs_in(self):
        with self.client() as c:
            s = c.new_session(self.dir)
            with self.assertRaises(self.sb.AcpError) as e:
                c.prompt(s, 'sign in')
            self.assertTrue(e.exception.signed_out)
            self.assertEqual(str(e.exception), 'Authentication required')

    def test_what_we_do_not_know_is_left_out_and_the_rest_goes_on(self):
        with self.client() as c:
            s = c.new_session(self.dir)
            self.assertEqual(c.prompt(s, 'news'), 'end_turn')
            self.assertEqual(self.said(), ['Still here'])
            self.assertEqual(c.unknown['hologram_chunk'], 1)
            until(lambda: any(d.get('id') == 'fs1' for d in self.got()))
        self.assertEqual([d['error']['code'] for d in self.got() if d.get('id') == 'fs1'], [-32601], 'a file is not read for it')

    def test_a_callback_that_fails_does_not_end_the_chat(self):
        with self.client(on_update=lambda *a: 1 / 0) as c:
            self.assertEqual(c.prompt(c.new_session(self.dir), 'hi'), 'end_turn')

    def test_a_lot_both_ways_at_once_does_not_get_stuck(self):
        with self.client() as c:
            s = c.new_session(self.dir)
            self.assertEqual(self.later(c.prompt, s, 'long')(), 'end_turn')
            self.assertEqual(self.later(c.prompt, s, 'y' * 2_000_000)(), 'end_turn')


class AskTest(AcpBase):
    def open_ask(self, c, text='ask'):
        s = c.new_session(self.dir)
        end = self.later(c.prompt, s, text)
        until(lambda: self.asked)
        return s, end, self.asked[0]

    def test_yes_and_no_reach_the_agent_once(self):
        for yes, want in ((True, 'o-allow_once'), (False, 'o-reject_once')):
            self.seen, self.asked, self.gone = [], [], []
            with self.client() as c:
                s, end, ask = self.open_ask(c)
                self.assertEqual((ask['session'], ask['call']['rawInput'], [o['kind'] for o in ask['options']]),
                                 (s, {'command': 'make'}, ['allow_once', 'allow_always', 'reject_once']))
                self.assertRaises(ValueError, c.answer, ask['key'], 'o-made-up')
                self.assertTrue(c.answer(ask['key'], self.sb.acp_option(ask, yes)))
                self.assertFalse(c.answer(ask['key'], want), 'the second one is too late')
                self.assertEqual(end(), 'end_turn')
                self.assertEqual(self.said(), [f'You said {want}'])
            self.assertEqual(self.gone, [])

    def test_a_question_nobody_answers_waits_and_is_never_a_yes(self):
        with self.client(answer_s=0.3) as c:
            s, end, ask = self.open_ask(c)
            time.sleep(1)  # longer than any other answer may take
            self.assertIn(ask['key'], c.asks)
            self.assertEqual((self.said(), self.gone), ([], []))
        self.assertIsInstance(end(), (str, self.sb.AcpGone))
        self.assertEqual(self.gone, [ask], 'closing the agent closes the question')
        self.assertFalse(c.answer(ask['key'], 'o-allow_once'))
        self.assertEqual([d['result']['outcome'] for d in self.got() if d.get('id') == 7], [{'outcome': 'cancelled'}])

    def test_a_stop_closes_the_question_and_one_that_comes_after_it(self):
        with self.client() as c:
            s, end, ask = self.open_ask(c)
            self.assertTrue(c.cancel(s))
            self.assertEqual((end(), self.gone), ('cancelled', [ask]))
            self.assertFalse(c.cancel(s), 'nothing runs any more')
            self.assertEqual(self.later(c.prompt, s, 'hi')(), 'end_turn')
            end = self.later(c.prompt, s, 'work')
            until(lambda: any(u['sessionUpdate'] == 'tool_call' for _, u, _ in self.seen))
            c.cancel(s)
            self.assertEqual(end(), 'cancelled')
            self.assertEqual(len(self.asked), 1, 'nobody is asked about a turn they stopped')

    def test_a_stop_never_gets_out_before_the_message_it_stops(self):
        with self.client() as c:
            s, real, did = c.new_session(self.dir), c.lock, []

            class Lock:  # a stop from another thread, at the first moment one can come in
                def __enter__(self):
                    return real.__enter__()

                def __exit__(self, *e):
                    real.__exit__(*e)
                    if s in c.turns and not did:
                        did.append(1)
                        did.append(c.cancel(s))

                def __getattr__(self, n):
                    return getattr(real, n)
            c.lock = Lock()
            self.assertEqual(self.later(c.prompt, s, 'work')(), 'cancelled')
        self.assertEqual(did, [1, True])
        self.assertEqual([d['method'] for d in self.got() if d.get('method') in ('session/prompt', 'session/cancel')], ['session/prompt', 'session/cancel'])

    def test_the_agent_can_take_its_question_back(self):
        with self.client() as c:
            s = c.new_session(self.dir)
            self.assertEqual(self.later(c.prompt, s, 'ask and take it back')(), 'end_turn')
            self.assertEqual((len(self.asked), self.gone, c.asks), (1, self.asked, {}))

    def test_a_question_that_could_not_be_answered_exactly_is_refused(self):
        with self.client() as c:
            s = c.new_session(self.dir)
            self.assertEqual(self.later(c.prompt, s, 'ask badly')(), 'end_turn')
            self.assertEqual((self.said(), self.asked), (['-32602 -32602 -32602'], []))
            self.assertEqual([a.get('garbled') for a in self.gone], [True] * 3, 'and whoever watches is told')

    def test_an_always_is_never_picked_for_a_plain_yes(self):
        opt = lambda *kinds: {'options': [{'id': f'{i}', 'name': 'n', 'kind': k} for i, k in enumerate(kinds)]}
        self.assertIsNone(self.sb.acp_option(opt('allow_always', 'reject_once'), True))
        self.assertIsNone(self.sb.acp_option(opt('allow_once', 'allow_once'), True), 'which of the two?')
        self.assertEqual(self.sb.acp_option(opt('allow_always', 'reject_once'), False), '1')

    def test_the_questions_are_never_turned_off(self):
        self.assertRaises(ValueError, self.client, argv=['agy', 'acp', '--dangerously-skip-permissions'])


class EndTest(AcpBase):
    def test_it_dies_in_the_middle_of_an_answer(self):
        for text in ('die', 'die, but leave a program'):
            self.seen = []
            with self.client() as c:
                s = c.new_session(self.dir)
                self.assertIsInstance(self.later(c.prompt, s, text)(), self.sb.AcpGone, text)
                self.assertEqual(self.said(), ['Half an ans'], 'what it said before stays')
                self.assertRaises(self.sb.AcpGone, c.prompt, s, 'hello?')
        with self.client() as c:  # and the chat goes on in a new start
            c.load_session(s, self.dir)
            self.assertEqual(self.said(replay=True), ['Half an ans'])

    def test_one_that_does_not_answer_is_given_up(self):
        with self.client('mute', answer_s=0.3) as c:
            self.assertRaises(subprocess.TimeoutExpired, c.new_session, self.dir)

    def test_one_that_keeps_talking_but_does_not_answer_is_given_up_too(self):
        with self.client() as c:
            s = c.new_session(self.dir)
        t = time.monotonic()
        c = self.client('chatty at initialize', start_s=1)
        self.addCleanup(c.close)
        self.assertIsInstance(self.later(c.__enter__)(), self.sb.AcpTooOld)  # (later: without a limit this fails, and doesn't hang)
        with self.client('chatty at session/new', answer_s=1) as c:
            self.assertIsInstance(self.later(c.new_session, self.dir)(), subprocess.TimeoutExpired)
        with self.client('chatty at session/load', answer_s=1) as c:  # what comes is of another chat
            self.assertIsInstance(self.later(c.load_session, s, self.dir)(), subprocess.TimeoutExpired)
        with mock.patch.object(self.sb, 'ACP_LOAD_S', 2.5), self.client('endless session/load', answer_s=2) as c:  # a past with no end
            began = time.monotonic()
            self.assertIsInstance(self.later(c.load_session, s, self.dir)(), subprocess.TimeoutExpired)
            self.assertGreaterEqual(time.monotonic() - began, 2.5, 'each piece gave it more time, up to the limit in all')
            self.assertTrue(self.said(replay=True))
        self.assertLess(time.monotonic() - t, 4 * (2.5 + self.sb.ACP_CLOSE_S) + 5)

    def test_one_that_makes_us_keep_too_much_is_ended_and_says_why(self):
        for text, why in (('flood', "doesn't take the answers"), ('ask 60 times', 'asked too much'), ('ask at great length', 'asked too much'),
                          ('one huge message', 'more in one message')):
            with self.subTest(text), self.client() as c:
                end = self.later(c.prompt, c.new_session(self.dir), text)()
                self.assertIsInstance(end, self.sb.AcpGone)
                self.assertIn(why, str(end))
                self.assertLess(c.owed, self.sb.ACP_OWED + 10_000)
                until(lambda: c.p.poll() is not None and not c.asks)
        self.assertEqual(len(self.gone), len(self.asked), 'no question of it stays open')

    def test_a_chat_with_a_huge_message_in_its_past_can_be_loaded_again(self):
        with self.client() as c:
            s = c.new_session(self.dir)
        texts = ['before', 'x' * 9_000_000, 'between', 'y' * 20_000_000, 'after']
        (self.dir / f'{s}.chat').write_text(''.join(json.dumps(['agent_message_chunk', t]) + '\n' for t in texts))
        for be in ('', 'id last'):  # what a message is about can come at its end
            with self.subTest(be), self.client(be) as c:
                for _ in range(2):
                    self.seen.clear()
                    self.assertIsNone(self.later(c.load_session, s, self.dir)())
                    self.assertEqual([(i, u.get('text') or u['content']['text'], r) for i, u, r in self.seen],
                                     [(s, 'before', True), (s, "A very large message isn't shown here.", True), (s, 'between', True), (s, 'after', True)])
                    self.assertEqual(self.seen[1][1]['sessionUpdate'], self.sb.ACP_TOO_LARGE)
        with self.client() as c:
            c.load_session(s, self.dir)
            self.assertEqual(c.prompt(s, 'hi'), 'end_turn')
        with self.client('huge elsewhere') as c:  # not of its past: it could be a question in another chat
            end = self.later(c.load_session, s, self.dir)()
            self.assertIsInstance(end, self.sb.AcpGone)
            self.assertIn('more in one message', str(end))

    def test_a_huge_message_is_told_by_its_session_field_in_either_way_of_writing(self):
        sid = 'chat/\u00e9 "1"'
        c = self.sb.AcpClient(['x'], self.dir, on_update=lambda *a: self.seen.append(a))
        c.p = mock.Mock()
        for ascii_only in (True, False):
            name = json.dumps(sid, ensure_ascii=ascii_only)
            for key, ours in ((f'"sessionId": {name}', True), (f'"sessionId":{name}', True), (f'"about":{name}', False),
                              ('"text":' + json.dumps(f'"sessionId":{name}', ensure_ascii=ascii_only), False)):
                with self.subTest(key):
                    c.loading, c.skipped = {sid: 0}, set()
                    line = ('{"a":"' + 'x' * 100 + '",' + key + '}\n').encode()
                    at = line.index(name[:4].encode()) if ours else 50
                    c.p.stdout.readline.side_effect = [line[at:]]  # and in two parts, cut in the middle of the name
                    self.assertIs(c._skip(line[:at]), ours)

    def test_one_question_about_a_big_file_can_be_answered(self):
        with self.client() as c:
            end = self.later(c.prompt, c.new_session(self.dir), 'ask about a big file')
            until(lambda: self.asked)
            self.assertGreater(self.asked[0]['size'], self.sb.ACP_ASK_ROOM)
            self.assertTrue(c.answer(self.asked[0]['key'], self.asked[0]['options'][0]['id']))
            self.assertEqual(end(), 'end_turn')
            self.assertIn('You said o-allow_once', self.said())

    def test_a_long_past_is_not_given_up_while_it_comes(self):
        with self.client() as c:
            s = c.new_session(self.dir)
        (self.dir / f'{s}.chat').write_text(''.join(json.dumps(['agent_message_chunk', str(i)]) + '\n' for i in range(150)))
        with self.client(answer_s=1) as c:  # 1.5 seconds in all, 0.01 between two
            c.load_session(s, self.dir)
            self.assertEqual(len(self.said(replay=True)), 150)

    def test_one_that_is_stuck_is_ended(self):
        c = self.client('stuck', start_s=5)
        with mock.patch.object(self.sb, 'ACP_CLOSE_S', 0.1), self.assertRaises(self.sb.AcpTooOld):
            c.__enter__()
        self.assertTrue((self.dir / 'pid').exists())
        self.assertIsNotNone(c.p.poll())

    def test_no_acp_or_another_version_of_it(self):
        for be, argv in (('newer', None), ('', [sys.executable, FAKE, 'chat'])):
            with self.assertRaises(self.sb.AcpTooOld):
                self.client(be, argv).__enter__()
        with self.assertRaises(self.sb.AcpGone):
            self.client(argv=[str(self.dir / 'nothing'), 'acp']).__enter__()


@unittest.skipIf(os.name == 'nt', 'the stand-in is a script')
class AntigravityTest(AcpBase):
    def setUp(self):
        super().setUp()
        exe = self.dir / 'agy'
        exe.write_text(f'#!/bin/sh\necho "$*" >> "{self.dir}/ran.txt"\nenv > "{self.dir}/env.txt"\nexec "{sys.executable}" "{FAKE}" "$@"\n')
        exe.chmod(0o755)
        p = mock.patch.dict(os.environ, SB_AGY_EXE=str(exe), FAKE_ACP_DIR=str(self.dir), ANTHROPIC_API_KEY='a', OPENAI_API_KEY='o',
                            CLAUDE_CODE_X='c', GEMINI_API_KEY='g', GOOGLE_API_KEY='g')
        p.start()
        self.addCleanup(p.stop)

    def test_a_chat_with_no_key_of_anyone(self):
        self.sb.agy_signed_put(True)  # (else Linux looks first where its sign-in is)
        with self.sb.agy_client(self.dir) as c:
            self.assertEqual(c.prompt(c.new_session(self.dir), 'hi'), 'end_turn')
        self.assertEqual((self.dir / 'ran.txt').read_text().split('\n')[:-1], ['--version', 'acp'])
        # (a Google key from the shell would be used in place of the sign-in)
        names = {x.split('=')[0] for x in (self.dir / 'env.txt').read_text().splitlines()}
        self.assertFalse(names & {'ANTHROPIC_API_KEY', 'OPENAI_API_KEY', 'CLAUDE_CODE_X', 'GEMINI_API_KEY', 'GOOGLE_API_KEY'})

    def test_a_version_without_acp_is_told_apart_and_never_started(self):
        for v in ('1.1.25', '1.5.27', 'none'):
            (self.dir / 'ran.txt').write_text('')
            (self.sb.paths()['state'] / 'agy_version.json').unlink(missing_ok=True)
            with mock.patch.dict(os.environ, FAKE_ACP_VERSION=v), self.assertRaisesRegex(self.sb.AcpTooOld, '1.5.28 or newer'):
                self.sb.agy_client(self.dir)
            self.assertEqual((self.dir / 'ran.txt').read_text(), '--version\n')

    def test_no_black_window_on_windows(self):
        ran = mock.Mock(side_effect=OSError(2, 'x'))
        with mock.patch.object(self.sb, 'IS_WIN', True):
            self.assertIsNone(self.sb.agy_version('agy', run=ran))
            self.assertRaises(self.sb.AcpGone, self.client(popen=ran).__enter__)
        self.assertEqual([c.kwargs.get('creationflags') for c in ran.call_args_list], [0x08000000] * 2)

    def test_not_installed(self):
        with mock.patch.dict(os.environ, SB_AGY_EXE=str(self.dir / 'no')), self.assertRaisesRegex(self.sb.AcpGone, "isn't installed"):
            self.sb.agy_client(self.dir)

    def test_it_is_no_account_a_person_adds(self):
        self.assertEqual(self.sb.AGENTS, ('claude', 'codex'))


if __name__ == '__main__':
    unittest.main()
