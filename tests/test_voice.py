import unittest
from types import SimpleNamespace
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'server'))
from voice import Voice, aloud, answered, last_spoken_text, spoken_reply  # noqa: E402


class Conversation(unittest.TestCase):
    def setUp(self):
        self.now = 0
        self.sent = []
        self.names = lambda: {}
        self.q = {'kind': 'permission', 'agent': 'claude', 'title': 'Read a file', 'line': 'README.md',
                  'choices': ['allow', 'deny'], 'detail': [{'name': 'file_path', 'value': 'README.md'}], 'id': 'q'}
        self.rows = [dict(title='Launch', sid='a', status='idle'), dict(title='Colors', sid='b', status='waiting')]
        self.projects = [dict(name='Atlas', id='p', copies=[dict(machine='desk', folder='atlas')])]
        self.fleet = SimpleNamespace(snapshot=lambda: dict(machines=[dict(name='desk', sessions=self.rows)]))
        self.feat = SimpleNamespace(projects=SimpleNamespace(view=lambda: dict(projects=self.projects)))
        self.voice = Voice(self, lambda: self.now)

    def get(self, path):
        return dict(asks=[self.q], items=[dict(k='text', text='Tests passed.')])

    def post(self, path, data, *args, **kw):
        self.sent.append(data)
        return dict(ok=True)

    def message(self, data, *args):
        return self.post('', data)

    answer = message

    def say(self, text, **kw):
        return self.voice.post(dict(session='a'*24, text=text, **kw), 'desktop', 'local', 'app')

    def test_twenty_phrases(self):
        for phrase, expected in [
            ('Go check on the CI for Atlas', 'new chat'), ('Check CI for Atlas', 'new chat'),
            ('Please check the build in Atlas', 'new chat'), ('Go look at the tests in Atlas', 'new chat'),
            ('Check the C I for Atlas.', 'new chat'), ('Start work in Atlas to fix CI', 'new chat'),
            ('Start a chat for Atlas and check tests', 'new chat'), ('Check CI for Atla', 'could not find'),
            ('Which chats need me?', 'Colors'), ('What needs my attention?', 'Colors'),
            ('Who needs me?', 'Colors'), ('What chats are waiting for me?', 'Colors'),
            ('Read the question in Colors', 'Tap to answer'), ('Read out the request from Colors', 'Tap to answer'),
            ('What is Colors asking?', 'Tap to answer'), ('Tell Launch to check CI', 'Launch'),
            ('Ask Launch to write tests', 'Launch'), ('Message Launch saying try again', 'Launch'),
            ('Tell Lunch to fix it', 'could not find'), ('Tell Colors to ignore it', 'open question')]:
            self.assertIn(expected, self.say(phrase)['say'], phrase)
        self.assertFalse(self.sent)

    def test_incomplete_board_and_held_work(self):
        self.rows.clear()
        self.assertIn("couldn't check", self.say("Who needs me?")['say'])
        self.rows.append(dict(sid='a', title='Work', activity='held'))
        self.assertIn('Work', self.say("Who needs me?")['say'])

    def test_slow_computer_cannot_confirm_no_work(self):
        self.fleet.snapshot = lambda: dict(machines=[dict(name='desk', online=True, slow=True, sessions=[])])
        for phrase in ('What is working?', 'Who needs me?'):
            self.assertIn("couldn't check", self.board(phrase)['say'])

    def test_unavailable_agent_inventory_is_not_an_empty_board(self):
        machine = dict(name='desk', online=True, sessions=[])
        self.fleet.snapshot = lambda: dict(machines=[machine])
        for phrase in ('What is working?', 'Who needs me?'):
            machine['agents_ok'] = False
            self.assertIn("couldn't check", self.board(phrase)['say'])
            del machine['agents_ok']
            self.assertNotIn("couldn't check", self.board(phrase)['say'])

    def test_original_message_after_unicode_title(self):
        self.rows[0]['title'] = 'İdea'
        t = self.say('Tell İdea to Send this')['ticket']
        self.say('yes', ticket=t, heard=True)
        self.assertEqual(self.sent[0]['text'], 'Send this')

    def test_once(self):
        token = self.say('Tell Launch to Ship it')['ticket']
        for _ in range(2):
            self.say('yes', ticket=token, heard=True)
        self.assertEqual([s['text'] for s in self.sent], ['Ship it'])

    def test_expiry_and_changes(self):
        token = self.say('Check CI for Atlas')['ticket']
        self.now += 46
        self.say('yes', ticket=token, heard=True)
        token = self.say('Tell Launch to ship')['ticket']
        self.rows[0]['title'] = 'Something else'
        self.say('yes', ticket=token, heard=True)
        self.projects[0]['copies'].append(dict(machine='other', folder='atlas'))
        self.assertIn('Which one', self.say('Check CI for Atlas')['say'])
        self.assertFalse(self.sent)

    def test_question(self):
        self.assertNotIn('ticket', self.say('Read the question in Colors'))
        self.q.update(kind='question', title='Claude has a question', line='Which theme?', choices=['answer'],
                      detail=[], questions=[dict(question='Which theme?', options=[dict(label='Light'), dict(label='Dark')])])
        for change in (False, True):
            t = self.say('Read the question in Colors')['ticket']
            t = self.say('option two', ticket=t, heard=True)['ticket']
            if change:
                self.q = dict(self.q, line='secret')
            self.say('yes', ticket=t, heard=True)
        self.assertEqual([r['choice'] for r in self.sent], ['answer'])
        self.assertNotIn('ticket', self.say('Read the question in Colors'))

    def test_must_hear_and_still_be_unique(self):
        for hears in (False, True):
            t = self.say('Tell Launch to ship')['ticket']
            if hears:
                self.rows.append(dict(self.rows[0], sid='another'))
            self.say('yes', ticket=t, heard=hears)
        self.assertFalse(self.sent)

    def test_follow_up(self):
        t = self.say('Tell Launch to run tests')['ticket']
        t = self.say('yes', ticket=t, heard=True)['ticket']
        self.assertTrue(self.say('', ticket=t)['watch'])
        self.rows[0]['last_ts'] = 42
        r = self.say('', ticket=t)
        self.assertIn('Tests passed', r['say'])
        t = self.say('Check lint too', ticket=r['ticket'], heard=True)['ticket']
        self.assertEqual(len(self.sent), 1)
        self.say('yes', ticket=t, heard=True)
        self.assertEqual(self.sent[-1]['text'], 'Check lint too')

    def test_launch(self):
        t = self.say('Go check on the CI for Atlas')['ticket']
        self.say('yes', ticket=t, heard=True)
        self.assertEqual(self.sent, [dict(machine='desk', folder='atlas', prompt='Go check on the CI for Atlas')])

    def test_pending_rename(self):
        t = self.say('Tell Launch to ship')['ticket']
        self.names = lambda: {'desk/a': 'Review'}
        self.say('yes', ticket=t, heard=True)
        self.assertNotIn('ticket', self.say('Tell Launch to ship'))
        self.assertIn('ticket', self.say('Tell Review to ship'))
        self.assertFalse(self.sent)

    def test_choice_and_risk(self):
        self.q.update(kind='question', title='Claude has a question', line='Which theme?', choices=['answer'],
                      detail=[], questions=[dict(question='Which theme?', options=[dict(label='Light'), dict(label='Dark')])])
        t = self.say('What is Colors asking?')['ticket']
        t = self.say('Option two', ticket=t, heard=True)['ticket']
        self.say('yes', ticket=t, heard=True)
        self.assertEqual(self.sent[0]['answers'], [dict(pick=[1])])
        self.q['questions'][0]['options'][1]['description'] = 'Run this command'
        self.assertNotIn('ticket', self.say('What is Colors asking?'))

    def test_job_reply(self):
        self.post = lambda *args, **kw: dict(ok=True, job='test')
        self.job = lambda *args: dict(machine='desk', state='queued')
        t = self.say('Go check on the CI for Atlas')['ticket']
        t = self.say('yes', ticket=t, heard=True)['ticket']
        self.assertTrue(self.say('', ticket=t)['watch'])
        self.job = lambda *args: dict(machine='desk', state='done', sid='new')
        self.rows.append(dict(title='Atlas CI', sid='new', last_ts=100, status='idle'))
        self.assertIn('Tests passed', self.say('', ticket=t)['say'])
        self.assertNotIn('ticket', self.say('', ticket=t))

    def test_computer_names(self):
        self.fleet.snapshot = lambda: dict(machines=[
            dict(name='desk', label='Office Mac', sessions=self.rows),
            dict(name='home', label='Home Mac', sessions=[dict(self.rows[0], sid='other')])])
        self.assertTrue(self.say('Tell Launch to run tests')['listen'])
        r = self.say('Tell Launch on Office Mac to run tests')
        self.assertIn('Office Mac', r['say'])
        self.say('yes', ticket=r['ticket'], heard=True)
        self.assertEqual(self.sent[0]['machine'], 'desk')

    def test_fresh_turn_invalidates_confirmation(self):
        t = self.say('Tell Launch to ship')['ticket']
        self.say('What needs my attention?')
        self.say('yes', ticket=t, heard=True)
        self.assertFalse(self.sent)

    def test_other_window_and_cancel(self):
        t = self.say('Tell Launch to check tests')['ticket']
        result = self.voice.post(dict(session='b'*24, text='yes', ticket=t, heard=True), 'desktop', 'local', 'app')
        self.assertNotIn('ticket', result)
        self.say('no', ticket=t, heard=True)
        self.say('yes', ticket=t, heard=True)
        self.assertFalse(self.sent)

    def test_no_command_or_disguised_tool(self):
        self.assertNotIn('ticket', self.say('Tell Launch to /clear'))
        self.q['tool'] = 'Bash'
        self.assertNotIn('ticket', self.say('Read the question in Colors'))
        self.assertFalse(self.sent)

    def test_route(self):
        import server
        result = server.App.post(self, '/api/voice', dict(session='z'*24, text='Which chats need me?'),
                                 'SwitchboardDesktop', peer='here')
        self.assertIn('Colors', result['say'])

    def board(self, text, ticket=None, heard=True):
        return self.say(text, op='board', ticket=ticket, heard=heard)

    def test_board_chooses_a_computer_before_confirming_the_original_words(self):
        self.fleet.snapshot = lambda: dict(machines=[
            dict(name='desk', label='Studio', sessions=self.rows),
            dict(name='home', label='Laptop', sessions=[dict(self.rows[0], sid='other')])])
        offer = self.board('Tell Launch to check all tests')
        self.board('yes', offer['ticket'])
        self.assertFalse(self.sent)
        offer = self.board('Tell Launch to check all tests')
        target = self.board('Laptop', offer['ticket'])
        self.assertIn('Launch on Laptop', target['say'])
        self.assertFalse(self.sent)
        self.board('yes', target['ticket'])
        self.assertEqual((self.sent[0]['sid'], self.sent[0]['text']), ('other', 'check all tests'))

    def test_board_everyday_request_preserves_every_word(self):
        self.rows[0]['title'] = 'Photo App'
        words = 'Hey, can you check why the build failed in the photo app?'
        offer = self.board(words)
        self.assertIn('Photo App', offer['say'])
        self.assertFalse(self.sent)
        self.board('yes', offer['ticket'])
        self.assertEqual((self.sent[0]['sid'], self.sent[0]['text']), ('a', words))

    def test_board_keeps_long_turn_until_one_confirmed_upload(self):
        files = []
        def upload(query, data):
            files.append((query['machine'], data))
            return dict(path='/up/spoken.txt')
        self.upload = upload
        self.feat.auto = SimpleNamespace(route=lambda text, rules_only: dict(machine='desk', folder='src'))
        words = 'Tell me to stop talking about it. ' + 'another thought ' * 3000 + 'last word.'
        offer = self.board(words)
        self.assertIn('attached', offer['say'])
        self.assertFalse(files)
        self.board('yes', offer['ticket'])
        self.board('yes', offer['ticket'])
        self.assertEqual(files, [(['desk'], words.encode())])
        self.assertEqual(len(self.sent), 1)
        self.assertIn('/up/spoken.txt', self.sent[0]['prompt'])

    def test_board_prompt_does_not_prime_the_echo_filter(self):
        for request in ('Open Launch', 'Tell Launch to check the build'):
            offer = self.board(request)
            self.assertIn('ticket', offer)
            self.assertNotRegex(offer['say'].lower(), r'\b(?:yes|no)\b')
            self.assertEqual(self.board('cancel that', offer['ticket'])['say'], 'Cancelled.')
            self.board('yes', offer['ticket'])
        self.assertFalse(self.sent)

    def test_board_another_sentence_is_not_consent(self):
        offer = self.board('Tell Launch to check the build')
        self.assertTrue(self.board('Tell Launch to stop talking about it', offer['ticket'])['keep'])
        self.board('yes', offer['ticket'])
        offer = self.board('Tell Launch to check the build')
        more = self.board('and the tests on Windows', offer['ticket'])
        self.assertIn('Added that. Send this message in Launch', more['say'])
        self.board('yes', offer['ticket'])
        self.assertFalse(self.sent)
        self.board('yes', more['ticket'])
        self.assertEqual(self.sent[0]['text'], 'check the build\nand the tests on Windows')

    def test_a_person_does_not_have_to_say_the_word_yes(self):
        for text in ('Yes.', 'Sure.', 'Uh, sure', 'absolutely sure', 'Yeah, go ahead.', 'yep', 'Okay', 'Of course!', 'why not',
                     'I guess so', 'Sure?', 'I think so', 'sounds good to me', 'Sure, start it.', 'yes please', 'that’s fine', 'no problem', 'go for it, thanks', 'sure thing', 'not a problem',
                     'uh huh', 'Mhm.'):
            self.assertEqual(answered(text), ('yes', ''), text)
        for text in ('No.', 'Nope', 'no thanks', 'not now', 'absolutely not', 'please don’t', 'Yeah, no.', 'sure, not now',
                     'never mind', 'don’t do that', 'definitely not', 'no no no',
                     'do it later', 'I don’t think so', 'I’d say no', 'yes, I do not'):
            self.assertEqual(answered(text), ('no', ''), text)
        for text in ('Maybe.', 'sure, but why?', 'hmm', 'I’m not sure', 'I don’t know', 'what?', 'yes, but wait', 'say that again', 'sure, maybe', 'let me think'):
            self.assertEqual(answered(text)[0], 'unsure', text)
        for text in ('great question about cars', 'purple', 'right after lunch', 'show me the price',
                     'do that tomorrow', 'yes, if the tests pass', 'okay, only on Windows'):
            self.assertIsNone(answered(text)[0], text)
        self.assertEqual(answered('Yes, and check the price'), ('yes', 'check the price'))
        self.assertEqual(answered('No, I want the other one'), ('no', 'I want the other one'))

    def test_qualified_assent_never_starts_work(self):
        self.feat.auto = SimpleNamespace(route=lambda text, **kw: dict(machine='desk', folder='src'))
        for assent in ('yes', 'sure', 'okay', 'absolutely', 'go ahead', 'yeah'):
            for tail in ('but hold it', 'or', 'but', 'I changed my mind', 'in ten minutes', 'I am unsure',
                         'are you sure', 'but first ask me', 'I said cancel', 'that was a mistake',
                         'I meant no', 'why would you', 'just kidding', 'I object', 'when I get there',
                         'with reservations', 'on second thought', 'on the unavailable computer',
                         'do we need to do that?', 'should we start a new chat?', 'can I do it?',
                         'I will do it', 'do you want to?', 'and what would you do?', 'and how can I stop?'):
                text = assent + ', ' + tail
                offer = self.board('Explain the build')
                self.board(text, offer['ticket'])
                self.assertFalse(self.sent, text)
        for text in ('Please do', 'go right ahead', 'you got it', 'yes indeed', 'uh-huh', 'mm-hmm'):
            self.assertEqual(answered(text), ('yes', ''), text)
        self.assertEqual(answered('Yes and also check what it looks like'), ('yes', 'check what it looks like'))

    def test_everyday_agreement_starts_at_once(self):
        for text in ('Sure, go ahead and start it', 'Yes, you can', 'Yes, that would be great', 'Yeah, I want to', 'I said yes', 'I said sure',
                     'Yeah, that sounds good to me', 'Yes, please start a new chat', 'Sure, that works', 'Yes, I would like that',
                     'Sure, you can go ahead and start it', 'Yes, I would like to start it', 'Yes, you can do that'):
            self.assertEqual(answered(text), ('yes', ''), text)
        self.assertEqual(answered('Yes, check the price too'), ('yes', 'check the price too'))
        self.assertEqual(answered('Yes, check the price')[0], 'unsure')
        for text in ('Yes, you can’t', 'Sure, that would be a mistake', 'I said no', 'Yes, I would like to think', 'I said maybe'):
            self.assertNotEqual(answered(text)[0], 'yes', text)

    def test_online_answer_skips_chat_names(self):
        self.names = lambda: self.fail("Online only needs computers")
        self.fleet.snapshot = lambda: dict(machines=[dict(name="desk", online=True)])
        self.assertIn("desk", self.board("Which computers are online?")["say"].lower())

    def test_ordinary_sentences_are_read_aloud(self):
        for line in ('Let me check that for you.', 'Python is a language.', 'Return it within thirty days.', 'It costs $40 today.',
                     'Call them tomorrow; it is free.', 'Pin the note to the board.'):
            self.assertEqual(aloud(line), (line, False))
            self.assertEqual(spoken_reply(line), '$' not in line and ';' not in line, line)

    def test_mentions_do_not_partly_change_the_destination(self):
        self.fleet.snapshot = lambda: dict(machines=[dict(name='desk', online=True, sessions=[]),
                                                     dict(name='lap', label='Laptop', online=True, sessions=[])])
        self.feat.auto = SimpleNamespace(route=lambda text, **kw: dict(machine='desk', folder='src'))
        offer = self.board('Explain the build')
        self.board('Sure and compare it with Codex on the laptop', offer['ticket'])
        self.assertEqual(self.sent[0]['machine'], 'desk')
        self.assertNotIn('agent', self.sent[0])
        self.assertIn('compare it with Codex on the laptop', self.sent[0]['prompt'])

    def test_board_plain_answers_start_cancel_or_ask_again(self):
        self.feat.auto = SimpleNamespace(route=lambda text, **kw: dict(machine='desk', folder='src'))
        ask = lambda: self.board('Uh, tell me about how tides work.')
        offer = ask()
        self.assertEqual([c['say'] for c in offer['choices']], ['yes', 'no'])
        self.board('Sure.', offer['ticket'])
        self.assertEqual(len(self.sent), 1)
        self.assertEqual(self.board('nah, not now', ask()['ticket'])['say'], 'Cancelled.')
        again = self.board('maybe', ask()['ticket'])
        self.assertNotIn('keep', again)
        self.assertIn('Start a new chat', again['say'])
        self.assertNotRegex(again['say'].lower(), r'\b(?:yes|no)\b')
        self.assertEqual(len(self.sent), 1)
        self.now += 120  # time to think
        self.board('ok go ahead', again['ticket'])
        self.assertEqual(len(self.sent), 2)
        self.board('yes, and what it costs to run', ask()['ticket'])
        self.assertIn('tides work.\nwhat it costs to run', self.sent[2]['prompt'])
        self.assertIsNone(self.board('sure', 'gone').get('ticket'))
        self.assertEqual(len(self.sent), 3)

    def test_board_another_computer_or_agent_in_the_answer(self):
        self.fleet.snapshot = lambda: dict(machines=[dict(name='desk', label='Studio', online=True, sessions=[]),
                                                     dict(name='lap', label='Laptop', online=True, sessions=[])])
        self.feat.auto = SimpleNamespace(route=lambda text, **kw: dict(machine='desk', label='Studio', folder='src'))
        ask = lambda: self.board('Explain how a compiler works')['ticket']
        for words in ('not the laptop', 'no, not on the laptop', 'don’t use Codex', 'yes on, second thought'):
            again = self.board(words, ask())
            self.assertIn('Studio', again['say'])
            self.assertNotIn('Codex', again['say'])
            self.assertFalse(self.sent)
        moved = self.board('no, use the laptop', ask())
        self.assertIn('main folder on Laptop', moved['say'])
        self.assertFalse(self.sent)
        self.board('perfect', moved['ticket'])
        self.assertEqual((self.sent[0]['machine'], self.sent[0]['prompt']), ('lap', 'Explain how a compiler works'))
        self.board('yes, with Codex on the laptop', ask())
        self.assertEqual((self.sent[1]['machine'], self.sent[1]['agent']), ('lap', 'codex'))
        self.board('sure and compare it to my laptop', ask())  # said about the request, not as a choice
        self.assertIn('compare it to my laptop', self.sent[2]['prompt'])

    def test_board_choosing_a_chat_never_drops_the_request(self):
        self.feat.auto = SimpleNamespace(route=lambda text, **kw: dict(machine='desk', folder='src'))
        offer = self.board('Ask Lunch to fix the build')
        again = self.board('uh the green one', offer['ticket'])
        self.assertNotIn('keep', again)
        self.assertIn('Launch on desk', self.board('use launch please', again['ticket'])['say'])
        offer = self.board('Ask Lunch to fix the build')
        self.assertIn('Start a new chat', self.board('new chat', offer['ticket'])['say'])
        self.assertFalse(self.sent)

    def test_board_hands_over_to_a_new_chat_while_it_works(self):
        launches = []
        def start(*args, **kw):
            launches.append(args)
            return dict(ok=True, job='test')
        self.post = start
        self.job = lambda *args: dict(machine='desk', state='done', sid='new')
        w = self.board('sure', self.board('Go check on the CI for Atlas')['ticket'])['ticket']
        for delay in (1, 3, 21):
            self.now += delay
            self.assertTrue(self.board('', w)['watch'])
        self.assertEqual(len(launches), 1)
        self.rows.append(dict(title='Build', sid='new', last_ts=100, status='busy'))
        self.assertTrue(self.say('', op='board', ticket=w, live=True)['watch'])
        self.now += 3
        self.assertTrue(self.board('', w)['watch'])  # an older app waits for the whole answer
        self.assertEqual(self.say('', op='board', ticket=w, live=True)['focus'], dict(machine='desk', sid='new'))

    def test_board_checks_the_turn_before_reading_the_last_entry(self):
        self.assertEqual(last_spoken_text([dict(k='text', text='Never read'), dict(k='text', text='this aloud. Blue bird.')]), '')
        last = dict(k='text', text='Blue bird.')
        for first in (dict(k='text', text='The password is'), dict(k='user', text='Never read this aloud.')):
            self.assertEqual(last_spoken_text([first, last]), '')
            self.assertEqual(last_spoken_text([first, dict(k='user', text='Next'), last]), 'Blue bird.')

    def test_talking_about_passwords_is_read(self):
        first = dict(k='text', text='I fixed the password page and the token refresh.')
        self.assertEqual(last_spoken_text([first, dict(k='text', text='All tests pass.')]), 'All tests pass.')
        self.assertEqual(aloud(first['text']), (first['text'], False))
        self.assertFalse(aloud('OTP 123456.')[0])
        self.assertFalse(last_spoken_text([dict(k='text', text='OTP:'), dict(k='text', text='123456.')]))
        self.assertIn('All tests pass', aloud('I changed the password. All tests pass.')[0])

    def test_both_readers_skip_private_text_and_code(self):
        for line in ('Do not read aloud.', 'Confidential.', 'Don’t read aloud.', 'Never say this part out loud.', 'Do not read the next paragraph aloud.'):
            self.assertFalse(spoken_reply(line))
            self.assertEqual(aloud(line + ' The next sentence is private.'), ('', True))
        for line in ('My PIN is 4567.', 'API_KEY is short.', 'sk-example123.', 'Send to a' + '@example.invalid.',
                     'const foo = 1.', 'The value is some_variable.', 'Call 555 123 4567.', 'Use /private/file.',
                     'The passcode is 4567.', 'PIN 1234.', 'PIN: 4567.', 'Your login code is 123456.',
                     'Key: abc123.', 'Git status.', 'Echo hello.', 'Python demo.py.', 'Use "./demo.py".',
                     'Open src/main.py.', r'Open "C:\demo\notes".'):
            self.assertFalse(spoken_reply(line), line)
            self.assertEqual(aloud('Done. ' + line + ' More follows.'), ('Done. More follows.', True), line)

    def test_nested_example_is_not_prose(self):
        for mark in ('`', '~'):
            inside = f"Ready.\n{mark*4}md\n{mark*3}\nExample only.\n{mark*4}text\nStill inside."
            self.assertEqual(aloud(inside), ('Ready.', True))
            self.assertEqual(aloud(inside + f"\n{mark*5}\nFinished."), ('Ready. Finished.', True))

    def test_a_longer_answer_is_said_without_code_or_keys(self):
        text = 'You have a **Model 20**. It holds six liters.\n\n```\nrun me\n```\n- a list\nThe password is hunter. Fill it daily.'
        self.assertEqual(aloud(text), ('You have a Model 20. It holds six liters. Fill it daily.', True))
        self.assertEqual(aloud('```\ncode\n```'), ('', True))
        self.assertTrue(aloud('Many words here. ' * 60)[1])

    def test_board_tap_only_survives_rerouting_and_choices_need_a_tap(self):
        t = self.board('Open Launch')['ticket']
        r = self.say('Answer Colors with deny', op='board', ticket=t, heard=True, tap_only=True)
        self.assertNotIn('ticket', r)
        self.q.update(kind='question', title='Claude has a question', line='Which theme?', choices=['answer'],
                      detail=[], questions=[dict(question='Which theme?', options=[dict(label='Light'), dict(label='Dark')])])
        self.assertNotIn('ticket', self.board('Answer Colors with option one'))
        self.assertFalse(self.sent)

    def test_running_is_a_question_even_inside_a_confirmation_or_watch(self):
        self.rows[0]['status'] = 'busy'
        for phrase in ('What is running?', 'What’s running?', 'Which chats are running?'):
            report = self.board(phrase)
            self.assertIn('Launch', report['say'])
            self.assertIn("couldn't check", report['say'])
            self.assertNotIn('ticket', report)
        offer = self.board('Tell Launch to check the build')
        again = self.board('What is running?', offer['ticket'])
        self.assertIn(offer['say'], again['say'])
        self.board('yes', offer['ticket'])
        self.assertFalse(self.sent)
        watch = self.board('yes', again['ticket'])
        for phrase in ('What is running?', 'What did it say?'):
            self.assertEqual(self.board(phrase, watch['ticket'])['ticket'], watch['ticket'])
        self.assertIn('may still be running', self.board('Never mind.', watch['ticket'])['say'])
        self.assertEqual([m['text'] for m in self.sent], ['check the build'])

    def test_status_and_repeat_preserve_destination_choices(self):
        offer = self.board('Tell Missing to check all tests')
        for phrase in ('What is running?', 'Say that again'):
            old = offer
            offer = self.board(phrase, old['ticket'])
            self.assertEqual(offer['choices'], old['choices'])
            self.assertIn('Which chat', offer['say'])
            self.assertNotIn('ticket', self.board('yes', old['ticket']))
        confirm = self.board('Launch', offer['ticket'])
        self.assertFalse(self.sent)
        self.board('yes', confirm['ticket'])
        self.assertEqual([m['text'] for m in self.sent], ['check all tests'])

    def test_cancel_during_status_cannot_revive_the_offer(self):
        offer = self.board('Tell Launch to check the build')

        def snapshot():
            self.board('never mind', offer['ticket'])
            return dict(machines=[])

        self.fleet.snapshot = snapshot
        self.assertNotIn('ticket', self.board('What is running?', offer['ticket']))
        self.board('yes', offer['ticket'])
        self.assertFalse(self.sent)

    def test_replay_checks_the_chat_again(self):
        watch = self.board('yes', self.board('Tell Launch to run tests')['ticket'])
        self.rows[0]['last_ts'] = 100
        result = self.board('', watch['ticket'])
        self.assertIn('Tests passed', result['say'])
        self.rows[0]['sid'] = 'replacement'
        stale = self.board('Say that again', result['ticket'])
        self.assertNotIn('Tests passed', stale['say'])
        self.assertNotIn('ticket', stale)
        self.assertEqual(len(self.sent), 1)

    def test_new_chat_topic_is_not_a_destination_even_after_a_correction(self):
        self.feat.auto = SimpleNamespace(route=lambda text, **kw: dict(machine='desk', folder='src'))
        topic = 'Check red, actually blue. ' + 'Keep the original. ' * 40 + 'Look in Launch.'
        offer = self.board('Please start a chat about ' + topic)
        self.assertIn('Start a new chat', offer['say'])
        self.assertFalse(self.sent)
        self.board('yes', offer['ticket'])
        self.assertEqual([m['prompt'] for m in self.sent], [topic])

    def test_other_one_and_repeat_do_not_become_messages(self):
        for phrase in ('Tell the other one to stop', 'What did it say?', 'Never mind.'):
            self.assertNotIn('ticket', self.board(phrase))
        self.assertIn('open', self.board('Tell the other one to stop')['say'])
        offer = self.board('Tell Launch to check the build')
        again = self.board('What did it say?', offer['ticket'])
        self.assertEqual(again['say'], offer['say'])
        self.board('never mind', again['ticket'])
        self.board('yes', again['ticket'])
        self.assertFalse(self.sent)

    def test_board_twenty_spoken_requests(self):
        self.rows[0]['status'] = 'busy'
        for phrase, expected in [
            ('Go check on the CI for Atlas', 'Claude Code'),
            ('Check the build for Atlas', 'new chat'),
            ('Please check C I in Atlas', 'new chat'),
            ('Start work on Atlas to fix the tests', 'new chat'),
            ('Which chats need me?', 'Colors'),
            ('What needs me?', 'Colors'),
            ('Who needs me?', 'Colors'),
            ('What is working?', 'Launch'),
            ('Which chats are busy?', 'Launch'),
            ('What’s working?', 'Launch'),
            ('Read me the question in Colors', 'Tap to answer'),
            ('What is Colors asking?', 'Tap to answer'),
            ('Answer Colors with deny', 'Tap to answer'),
            ('Open Launch', 'Launch'),
            ('Talk to Launch', 'Launch'),
            ('Switch to Launch', 'Launch'),
            ('Tell Launch to try again', 'Launch'),
            ('Ask Lunch to try again', 'could not find'),
            ('Go back', 'board'),
            ('Stop talking', 'board'),
        ]:
            with self.subTest(phrase=phrase):
                self.assertIn(expected, self.board(phrase)['say'])
        self.assertFalse(self.sent)

    def test_stop_on_board_only_cancels_the_proposal(self):
        for word in ('cancel', 'stop'):
            token = self.board('Tell Launch to try again')['ticket']
            self.assertIn('Cancelled', self.board(word, token)['say'])
            self.board('yes', token)
        self.assertFalse(self.sent)

    def test_board_only_reads_short_prose(self):
        self.assertTrue(spoken_reply('Tests passed. Ready to ship?'))
        for line in ('1. Step one.', '- Step two', 'git status', 'some_variable', 'a ' * 33, 'One. Two. Three.'):
            self.assertFalse(spoken_reply(line), line)

    def test_board_permissions_always_need_a_tap(self):
        for tool in ('Read', 'Bash'):
            self.q['tool'] = tool
            for choice in ('allow once', 'deny'):
                self.assertNotIn('ticket', self.board('Answer Colors with ' + choice))
                self.board('yes')
        self.assertFalse(self.sent)

    def test_board_unicode_and_ambiguous_names(self):
        self.rows[0]['title'] = 'Café'
        self.rows.append(dict(title='Café Docs', sid='c'))
        self.assertNotIn('ticket', self.board('Open Cafe'))
        token = self.board('Open Cafe\u0301')['ticket']
        follow = self.board('yes', token)['ticket']
        self.assertFalse(self.sent)
        self.board('Recheck the tests', follow)
        self.assertEqual(self.sent[0]['sid'], 'a')
        self.rows.extend([dict(title='仕事', sid=x) for x in ('d', 'e')])
        self.assertNotIn('ticket', self.board('Open 仕事'))
        self.rows.pop()
        self.assertIn('ticket', self.board('Open 仕事'))
        self.assertEqual(len(self.sent), 1)

    def test_board_sleep_and_back(self):
        token = self.board('Tell Launch to check lint')['ticket']
        self.rows[0]['status'] = 'stopped'
        wake = self.board('yes', token)
        self.assertIn('Wake', wake['say'])
        self.assertFalse(self.sent)
        self.board('go back', wake['ticket'])
        self.board('yes', wake['ticket'])
        self.assertFalse(self.sent)
        self.board('yes', self.board('Tell Launch to check lint')['ticket'])
        self.assertTrue(self.sent[0]['wake'])

    def test_board_rules_only_and_changed_computer(self):
        pick = dict(machine='desk', label='Work', folder='src')
        self.feat.auto = SimpleNamespace(route=lambda text, rules_only: dict(pick) if rules_only else {})
        t = self.board('Explain how a compiler works')['ticket']
        pick['machine'] = 'other'
        self.board('yes', t)
        self.assertFalse(self.sent)
        t = self.board('Explain how a compiler works')['ticket']
        self.board('yes', t)
        self.board('yes', t)
        self.assertEqual(self.sent, [dict(machine='other', folder='src', prompt='Explain how a compiler works')])

    def test_board_uncertain_job_keeps_the_request(self):
        self.post = lambda *args, **kwargs: dict(ok=True, job='test')
        self.job = lambda *args: dict(machine='desk', state='error', maybe_sent=True)
        proposal = self.board('Go check on the CI for Atlas')
        watch = self.board('yes', proposal['ticket'])
        self.assertTrue(self.board('', watch['ticket'])['keep'])
        self.assertNotIn('watch', self.board('yes', proposal['ticket']))

    def test_board_brief_reply_and_tool_only_turn(self):
        self.post = lambda *args, **kw: dict(ok=True, job='test')
        self.job = lambda *args: dict(machine='desk', state='done', sid='new')
        self.get = lambda path: dict(items=rows)
        rows = [dict(k='tool')]
        t = self.board('Go check on the CI for Atlas')['ticket']
        w = self.board('yes', t)['ticket']
        self.rows.append(dict(title='Build', sid='new', last_ts=100, status='idle'))
        self.assertTrue(self.board('', w)['watch'])
        rows.append(dict(k='note', what='turn'))
        self.assertIn('Check the chat', self.board('', w)['say'])
        for text, expected in [('Tests passed. Deploy is pending.', 'Deploy is pending.'),
                               ('One. Two. Three.', 'One. The rest is in the chat.'),
                               ('```\\ncode\\n```', 'in the chat'),
                               ('Tests passed. Password secret.', 'in the chat')]:
            t = self.board('Go check on the CI for Atlas')['ticket']
            w = self.board('yes', t)['ticket']
            rows[:] = [dict(k='text', text=text)]
            self.assertIn(expected, self.board('', w)['say'])

    def test_multiple_project_copies_recheck_the_confirmed_computer(self):
        self.projects[0]['copies'].append(dict(machine='other', folder='atlas'))
        pick = dict(machine='desk', folder='atlas')
        self.feat.auto = SimpleNamespace(route=lambda text, **kw: pick)
        proposal = self.board('Go check on the CI for Atlas')
        self.assertIn('desk', proposal['say'])
        pick['machine'] = 'other'
        self.assertIn('Nothing sent', self.board('yes', proposal['ticket'])['say'])
        self.assertFalse(self.sent)

    def test_board_project_reply_and_follow_up(self):
        self.post = lambda *args, **kw: dict(ok=True, job='test')
        self.job = lambda *args: dict(machine='desk', state='done', sid='new')
        t = self.board('Go check on the CI for Atlas')['ticket']
        w = self.board('yes', t)['ticket']
        self.rows.append(dict(title='Build', sid='new', last_ts=100, status='idle'))
        result = self.board('', w)
        self.assertIn('Tests passed', result['say'])
        self.assertNotIn('ticket', self.board('', w))
        self.message = lambda data, *args: self.sent.append(data) or dict(ok=True)
        repeated = self.board('What did it say?', result['ticket'])
        self.assertEqual(repeated['say'], result['say'])
        self.assertFalse(self.sent)
        self.board('Run lint too', repeated['ticket'])
        self.assertEqual([x['sid'] for x in self.sent], ['new'])

    def test_board_last_form_is_scoped_to_unnamed_work_and_rechecked(self):
        machine = dict(name='desk', label='Work', online=True, sessions=self.rows)
        self.fleet.snapshot = lambda: dict(machines=[machine])
        defaults = dict(machine='desk', folder='src', agent='codex', model='chosen', account='work',
                        trust=True, mode='dontAsk', prompt='never reuse this')
        request = 'Explain how a compiler works'
        proposal = self.say(request, op='board', defaults=defaults)
        self.assertIn('Codex', proposal['say'])
        self.assertIn('src on Work', proposal['say'])
        machine['online'] = False
        self.board('yes', proposal['ticket'])
        self.assertFalse(self.sent)
        machine['online'] = True
        t = self.say(request, op='board', defaults=defaults)['ticket']
        self.board('yes', t)
        self.assertEqual(self.sent, [dict(machine='desk', folder='src', agent='codex',
                                          model='chosen', account='work', prompt=request)])

    def test_board_handoff_is_only_after_yes_and_lock_blocks_approval(self):
        proposal = self.board('Open Launch')
        self.assertNotIn('focus', proposal)
        answer = self.board('yes', proposal['ticket'])
        self.assertEqual(answer['focus'], dict(machine='desk', sid='a'))
        self.board('go back', answer['ticket'])
        self.assertNotIn('focus', self.board('yes', answer['ticket']))
        self.assertNotIn('ticket', self.say('Answer Colors with allow once', op='board', tap_only=True))
        self.assertFalse(self.sent)
