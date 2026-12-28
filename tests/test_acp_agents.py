"""What differs from one agent over ACP to another (AcpAgent), tried with a made-up second one beside Antigravity: a whole chat of
its own, with its own name, switches and models. And that Antigravity's words and files are what they were."""
import json, os, re, time, unittest
from unittest import mock
from tests import test_acp_chats as chats  # (its tests stay its own)
from tests.helpers import until

UNKNOWN = "This version of Switchboard doesn't know that chat's agent. Update Switchboard on this computer."


@chats.NO_JOB
class Base(chats.ChatBase):
    """`quill`: it runs the same stand-in, and says as little about itself as an agent can."""
    def setUp(self):
        super().setUp()
        sb, test = self.sb, self

        class Quill(sb.AcpAgent):
            id, name, maker, cli, need = 'quill', 'Quill', 'Nobody', 'Quill CLI', '1.0.0'
            key, answers = 'quill_chats', 'quill_answers'

            def find(self, now=None, wait=True, again=False):
                return os.environ['SB_AGY_EXE'], '1.0.0'

            def new(self, ver):
                return ver == '1.0.0'

            def client(self, cwd, chat=None, **kw):
                return sb.acp_client(self, self.find()[0], cwd, self.env(), chat, **kw)

            def listed(self, now):
                return {'quill': {'state': 'ok'}}

            def sure(self, now, ask=False, tried=False):
                test.asked.append((ask, tried))

            def tried(self, cwd):
                return None

            def signed_out(self):
                test.asked.append('signed out')
        self.asked, self.quill = [], Quill()
        sb.ACP_AGENTS['quill'] = self.quill
        sb.AGENT_WORDS['quill'], sb.AGENT_MAKERS['quill'] = 'Quill', 'Nobody'
        self.on.add('quill_chats')
        sb.SB_HOME.mkdir(parents=True, exist_ok=True)
        sb.agent_conf_update(lambda d: dict(d, options={'quill_chats': False}))  # a server that knows it (self.on turns it on)
        self.here()  # a keeper of its own process wouldn't know it

    def begin(self, prompt='hello', **kw):
        sid = self.ok('job', id=self.ok('start', agent='quill', folder='proj', prompt=prompt, **kw)['job'])['sid']
        self.sids.append(sid)
        return sid


class SecondAgentTest(Base):
    def test_a_chat_of_its_own(self):
        sid = self.begin()
        self.quiet(sid)
        self.assertEqual(self.lines(sid), ['user: hello', 'text: You wrote: hello'])
        row = self.row(sid)
        self.assertEqual((row['agent'], row['account'], self.ok('transcript', sid=sid)['agent']), ('quill', 'quill', 'quill'))
        self.ok('stop', sid=sid)
        self.ok('say', sid=sid, text='again')
        self.quiet(sid)
        self.assertEqual(self.lines(sid)[2:], ['user: again', 'text: You wrote: again'])
        self.assertEqual(self.sb.acp_get(sid)['account'], 'quill')
        self.assertTrue(all('_meta' not in d['params'] for d in self.got('session/new') + self.got('session/resume')), "Antigravity's way to add words is not tried on it")
        self.assertFalse(self.sb._agy_signed_file().exists(), "it says nothing about Antigravity's sign-in")
        # Start to History (#170): appears in browse with its own agent id, even after dismiss
        self.ok('rename', sid=sid, name='Quill history test')
        self.ok('dismiss', sid=sid)
        self.assertIsNone(self.row(sid))
        br = self.ok('browse', since=0)
        self.assertIn(sid, br['all'])
        hit = next(r for r in br['rows'] if r['sid'] == sid)
        self.assertEqual((hit['agent'], hit['account'], hit['title'], hit['first_prompt'], hit['last_prompt']),
                         ('quill', 'quill', 'Quill history test', 'hello', 'again'))

    def test_its_name_in_every_text(self):
        sid = self.begin('')
        self.assertEqual(self.row(sid)['title'], 'New Quill chat')
        self.assertIn('Quill chats end by themselves', self.rpc('stop', sid=sid, if_idle=True)['error'])
        self.assertIn('Quill chats do not do that yet', self.rpc('compact', sid=sid)['error'])
        self.assertIn("Quill's model can't be picked", self.rpc('start', agent='quill', folder='proj', model='x')['error'])
        self.ok('say', sid=sid, text='sign in')
        self.quiet(sid)
        note = next(i for i in self.items(sid) if i['k'] == 'note')
        self.assertEqual((note['text'], note['code']), ('Quill is signed out on this computer. Sign in, then send the message again.', 'sign_in'))
        self.assertEqual(self.asked[-1], 'signed out')
        self.ok('say', sid=sid, text='work')
        until(lambda: self.rpc('busy', sid=sid)['replying'], 'it works')
        self.assertEqual(self.ok('busy', sid=sid)['summary'], 'Quill is still replying.')
        self.on.discard('quill_chats')
        self.assertEqual(self.rpc('say', sid=sid, text='x')['error'], 'Quill is turned off in Switchboard.')
        self.assertTrue(self.rpc('start', agent='antigravity', folder='proj')['ok'], "Antigravity's switch is another one")

    def test_nothing_it_does_not_say_is_allowed(self):
        bare = type('Bare', (self.sb.AcpAgent,), {'name': 'Bare'})()
        self.assertEqual((bare.todo_free('.'), bare.own_todo({}), bare.own_words('x'), bare.new('9.9.9'), bare.listed(0), bare.pick(None)),
                         (False, False, None, False, {}, {}))
        self.assertFalse(self.sb.acp_gate_on(bare))
        self.assertRaises(ValueError, bare.pick, 'x')

    def test_the_list_names_both(self):
        with mock.patch.object(self.sb, 'agy_or_nothing', return_value={'antigravity': {'state': 'old'}}):
            self.assertEqual(self.sb.acp_or_nothing(0), {'antigravity': {'state': 'old'}, 'quill': {'state': 'ok'}})
            with mock.patch.object(self.quill, 'listed', side_effect=RuntimeError):
                self.assertEqual(self.sb.acp_or_nothing(0), {'antigravity': {'state': 'old'}}, 'only its own part is missing')
        self.assertEqual(self.sb.agents_there({'antigravity': {'state': 'ok'}, 'quill': {'state': 'missing'}}), {'antigravity': {}})

    def test_a_switch_to_it_and_from_it(self):
        self.assertEqual(self.sb._handover_can('quill', None, str(self.root / 'proj'), None, 0), 'quill')
        self.assertEqual(self.asked[-1], (True, True))
        sid = self.begin()
        self.quiet(sid)
        self.assertEqual(self.sb._handover_old(sid, time.time())['agent'], 'quill')


class SecondAgentCardTest(Base):
    card, answer, said, quiet_card = chats.CardTest.card, chats.CardTest.answer, chats.CardTest.said, chats.CardTest.quiet_card

    def setUp(self):
        super().setUp()
        self.on.add('acp_cards')
        self.sb.SB_HOME.mkdir(parents=True, exist_ok=True)

    def conf(self, **kw):
        """This computer's own settings, as a server that knows both agents leaves them."""
        real = self.sb.agent_conf()
        p = mock.patch.object(self.sb, 'agent_conf', lambda: dict(real, **kw))
        p.start()
        self.addCleanup(p.stop)

    def test_its_card(self):
        self.conf(quill_answers=True)
        sid = self.begin('ask')
        card = self.card(sid)
        self.assertEqual(card['agent'], 'quill')
        self.assertEqual([d['name'] for d in card['detail']], ['command', 'folder', "in Quill's words", "yes, in Quill's words"])
        self.assertIn("Quill can't take a message with a no", self.answer(sid, card, 'deny', message='x')['error'])
        self.assertTrue(self.answer(sid, card, 'allow')['ok'])
        self.assertEqual(self.said(sid), 'o-allow_once')
        self.assertEqual(self.ok('asks', sid=sid)['past'][0]['choice'], 'allow')

    def test_each_has_its_own_switch_for_answers(self):
        self.conf(agy_answers=True)
        sid = self.begin('ask')
        self.quiet(sid)
        note = next(i for i in self.items(sid) if i['k'] == 'note' and i.get('text'))
        self.assertEqual((self.said(sid), note['code']), ('o-reject_once', 'quill_answers'))
        self.assertTrue(note['text'].startswith('Quill asked for permission here, and the answer was no'), note)
        self.assertNotIn('Antigravity', note['text'])
        self.assertTrue(self.sb.agy_gate_on())

    def test_a_field_cannot_pass_for_its_words(self):
        card = self.sb.acp_card({'toolCallId': 'c', 'title': 't', 'kind': 'other', 'rawInput': {"in Quill's words": 'x', 'CommandLine': 'y'}}, [], '/w', self.quill)
        self.assertEqual([d['name'] for d in card['detail']][:2], ["input: in Quill's words", 'command line'], "and Antigravity's names mean nothing here")


class UnknownAgentTest(chats.ChatBase):
    """A record another version of Switchboard wrote, for an agent this one doesn't have."""
    def test_it_is_left_alone(self):
        sid = self.start('hello')
        self.quiet(sid)
        self.ok('stop', sid=sid)
        self.sb.acp_set(sid, account='quill')
        self.assertIn("doesn't know that chat's agent", self.rpc('start', agent='quill', folder='proj', prompt='x')['error'])
        began = len(self.got('initialize'))
        self.assertIsNone(self.row(sid))
        self.assertEqual(self.rpc('say', sid=sid, text='x')['error'], UNKNOWN)
        self.assertEqual(self.rpc('resume', sid=sid, prompt='x')['error'], UNKNOWN)
        self.sb._acp_post(sid, 'say', 'x')
        with self.assertRaisesRegex(ValueError, re.escape(UNKNOWN)):
            self.sb.acp_run_main(sid)
        self.assertFalse(self.sb.acp_running(sid))
        self.assertEqual(len(self.got('initialize')), began, 'no program was started for it')


class AntigravityTest(chats.ChatBase):
    """What people who have it would notice."""
    def test_a_chat_from_before_goes_on(self):
        for account in ({'account': 'antigravity'}, {}):  # (every version wrote it down; a record without it can only be from Antigravity)
            sid = f'0f0e0d0c-0000-4000-8000-00000000000{len(account)}'
            (self.fake / 'old.chat').write_text('')
            p = self.sb._acp_file(sid, 'json')
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_text(json.dumps({'sid': sid, 'agent': 4242, **account, 'cwd': str(self.root / 'proj'), 'name': None, 'created': time.time(), 'status': 'idle',
                                     'first': 'hi', 'session': 'old', 'used': True, 'can': {'load': True, 'resume': True}, 'agent_at': 1.0}))
            self.sids.append(sid)
            self.assertEqual((self.row(sid)['agent'], self.row(sid)['account'], self.row(sid)['title']), ('antigravity', 'antigravity', 'hi'))
            self.ok('say', sid=sid, text='hello')
            self.quiet(sid)
            self.assertEqual(self.lines(sid)[-2:], ['user: hello', 'text: You wrote: hello'])
        self.assertEqual(self.got('session/new'), [])
        br = self.ok('browse', since=0)
        self.assertIn(self.sids[-1], br['all'])
        hit = next(r for r in br['rows'] if r['sid'] == self.sids[-1])
        self.assertEqual((hit['agent'], hit['title'], hit['last_prompt']), ('antigravity', 'hi', 'hello'))

    def test_what_is_written_down_for_a_new_chat(self):
        sid = self.start('')
        d = json.loads(self.sb._acp_file(sid, 'json').read_text())
        self.assertRegex(d['start_job'], '^[0-9a-f]{8,}$')  # the start that made it, so a lost answer can be looked up
        self.assertEqual({k: v for k, v in d.items() if k not in ('created', 'cwd', 'start_job')},
                         {'sid': sid, 'agent': 'antigravity', 'account': 'antigravity', 'name': None, 'status': 'idle', 'first': None})

    def test_its_words(self):
        sb, agy = self.sb, self.sb.ACP_AGENTS['antigravity']
        texts = [getattr(sb, k) for k in dir(sb) if k.startswith('ACP_') and isinstance(getattr(sb, k), str)] + list(sb.ACP_ENDS.values())
        self.assertGreater(len(texts), 15)
        self.assertEqual([agy.words(x) for x in texts], texts)
        self.assertEqual((agy.name, agy.maker, agy.cli, agy.need, agy.key, agy.answers), ('Antigravity', 'Google', 'Antigravity CLI', '1.5.28', 'acp_chats', 'agy_answers'))
        self.assertEqual((agy.code(sb.ACP_SIGN_IN), agy.code(sb.ACP_GATE_OFF), agy.code('x')), ('sign_in', 'agy_answers', None))
        self.assertEqual((sb.AGENT_WORDS, sb.AGENT_MAKERS), ({'claude': 'Claude Code', 'codex': 'Codex', 'antigravity': 'Antigravity', 'opencode': 'OpenCode', 'copilot': 'GitHub Copilot'},
                                                            {'claude': 'Anthropic', 'codex': 'OpenAI', 'antigravity': 'Google', 'opencode': "the model's provider", 'copilot': "GitHub or the model's provider"}))
        self.assertEqual(agy.own_words('x'), {'antigravity': {'systemPrompt': {'append': 'x'}}})
        self.assertEqual(sb.SETUP_NAMES['antigravity'], agy.cli)


if __name__ == '__main__':
    unittest.main()
