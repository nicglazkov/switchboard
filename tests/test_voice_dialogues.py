"""Whole board conversations. Carry only the ticket the app actually received."""
import re
import unittest

from tests.test_voice_words import setup
from tests.test_voice import SPOKEN


class BoardDialogues(unittest.TestCase):
    def play(self, turns, expected=(), prepare=None, helper=False, tap_only=None):
        board = setup()
        if prepare:
            prepare(board)
        self.assertTrue(4 <= len(turns) <= 10)
        ticket = None
        for words, fragment in turns:
            heard = not words.startswith('~')
            request = dict(session='a'*24, text=words.lstrip('~'), op='board', ticket=ticket, heard=heard, helper=helper)
            if tap_only is not None:
                request['tap_only'] = tap_only
            result = board.voice.turn(request, 'desktop', 'local', 'app')
            line = result['say']
            self.assertIn(fragment, line, words)
            self.assertLessEqual(line.count('?'), 1, line)
            self.assertLessEqual(len(re.split(r'(?<=[.?!])\s+', line)), 2, line)
            self.assertLessEqual(len(line.split()), 40, line)
            ticket = result.get('ticket')
        actual = []
        for sent in board.sent:
            if 'prompt' in sent:
                actual.append((sent['machine'], sent.get('agent'), sent['prompt'].removesuffix(SPOKEN)))
            else:
                actual.append((sent['sid'], sent.get('text', sent.get('when'))))
        self.assertEqual(actual, list(expected))

    def test_walking_agreement_after_a_question_back(self):
        for question in ('Which computer?', 'Are you sure?', 'Where will it run?', 'What did I ask?',
                         'Yes, and how long will that take?', 'Sure, and what computer will it run on?',
                         'Yes, if the tests pass'):
            with self.subTest(question=question):
                self.play([('Start a chat on Laptop to run lint', 'Laptop'), (question, 'Laptop'),
                           ('~sure', 'Laptop'), ('Uh, yeah go for it', 'On it')],
                          [('laptop', None, 'run lint')])

    def test_pause_and_blank_input_keep_both_buttons(self):
        for pause in ('Please hold on', 'Hold on, please', 'Just a second', 'Wait', 'Give me a second', 'One second', 'One moment', 'Uh, hold on'):
            board = setup()
            offer = board.board('Tell Launch to retry')
            again = board.board(pause, offer['ticket'])
            self.assertIn('Take your time', again['say'])
            for line in ('', 'sure'):
                again = board.board(line, again['ticket'], heard=False)
                self.assertTrue(again['confirm'])
                self.assertIn('Send', again['say'])
                self.assertEqual([c['say'] for c in again['choices']], ['yes', 'no'])
            self.assertIn('Cancelled', board.board('Stop working, please', again['ticket'])['say'])
            self.assertFalse(board.sent)

    def test_long_board_titles_leave_room_for_the_question(self):
        def prepare(board):
            board.rows[-1].update(title='Is it ready? It passed. ' + 'Read ' * 20, status='busy')
        self.play([('Tell Launch to retry', 'Send'), ('Who is working?', 'Working'),
                   ('Say that again', 'Send'), ('Nah', 'Cancelled')], prepare=prepare)
        board = setup()
        board.rows[0]['title'] = 'Ready? Run. Again'
        offer = board.board('Open Ready? Run. Again')
        self.assertEqual(offer['say'].count('?'), 1)
        self.assertIn('Talk to Ready Run Again', offer['say'])

    def test_walk_status_during_a_pending_message(self):
        for index, (words, expected) in enumerate(WALK):
            with self.subTest(words=words):
                status = words, expected
                if index < 4:
                    self.play([('Tell Launch to retry', 'Send'), status,
                               ('Say that again', 'Send'), ('Yes', 'On it')], [('a', 'retry')])
                elif index < 8:
                    self.play([('New chat', 'work on'), status, ('On the laptop', 'work on'),
                               ('Compare the two layouts', 'Laptop'), ('Cancel', 'Cancelled')])
                elif index < 12:
                    self.play([('Open Launch', 'Talk'), ('Yes', 'Talking'), status,
                               ('Show the results', 'On it')], [('a', 'Show the results')])
                elif index < 16:
                    self.play([('Ask Launch to retry', 'Send'), status, ('~with logging', 'Added'),
                               ('Yes', 'On it')], [('a', 'retry\nwith logging')])
                else:
                    self.play([('Open Launch', 'Talk'), status, ('Actually, open Max', 'Talk to Max'),
                               ('Yes', 'Talking'), ('Go back', 'board')])

    def test_pause_before_the_topic_and_correct_before_starting(self):
        self.play([('Start a Codex chat', 'work on'), ('Uh, wait', 'Take your time'),
                   ('Run lint', 'Codex'), ('Give me a moment', 'Take your time'),
                   ('Actually, open Launch', 'Talk'), ('yes', 'Talking'),
                   ('Stop changing the theme', 'On it')], [('a', 'Stop changing the theme')])
        self.play([('Go back', 'board'), ('Are you still there?', 'here'), ('Start a chat on Laptop to check prices', 'Laptop'),
                   ('Actually, start a chat on Laptop to run lint', 'Laptop'), ('Yes', 'On it')],
                  [('laptop', None, 'run lint')])

    def test_pause_before_the_question_finishes_cannot_replace_it(self):
        self.play([('Tell Launch to retry', 'Send'), ('~Uh, wait', 'Send'),
                   ('Stop, please', 'Cancelled'), ('Yes', 'Nothing pending')])

    def test_sensitive_questions_do_not_take_a_spoken_yes(self):
        for kind, line in [('permission', 'Read a file?'), ('question', 'Buy the plan?'),
                           ('question', 'Delete the folder?'), ('plan', 'Leave plan mode?')]:
            with self.subTest(kind=kind, line=line):
                def prepare(board):
                    board.q.update(kind=kind, line=line)
                    if kind == 'question':
                        board.q.update(title='Claude has a question', choices=['answer'], detail=[],
                                       questions=[dict(question=line, options=[dict(label='Yes'), dict(label='No')])])
                self.play([('Who needs me?', 'Colors'), ('What is Colors asking?', 'Tap'),
                           ('Answer Colors with yes', 'Tap'), ('Yes', 'Nothing pending')],
                          prepare=prepare, tap_only=False)

    def test_follow_up_needs_a_name(self):
        self.play([('What needs attention?', 'Colors'), ('The first one', 'Talk to Colors'),
                   ('Yes but wait', 'Talk'), ('Cancel', 'Cancelled')])
        self.play([('Open checkout', 'Which chat'), ('Send a message', 'Which chat'),
                   ('Actually make that blue', 'Which chat'), ('Send it', 'Which chat'),
                   ('Garden', 'Talk'), ('Cancel', 'Cancelled')])
        self.play([("What’s waiting?", 'Colors'), ('Read the first one', 'Tests passed'),
                   ('Allow it once', 'Tap'), ('Deny it', 'Tap'), ('Skip it', 'Nothing pending')])

    def test_read_the_other_answer_without_opening_it(self):
        self.play([('What is running?', 'Garden'), ('Read that one', 'Which chat'),
                   ('The second one', 'Garden on desk said'), ('Thanks', 'help')],
                  prepare=lambda b: b.rows[-1].update(status='busy'))

    def test_replaced_question_does_not_change_the_reference(self):
        b = setup()
        self.assertIn('Colors', b.board('Who needs me?')['say'])
        b.rows[1]['status'] = 'idle'
        b.rows[2]['status'] = 'waiting'
        self.assertIn('changed', b.board('The one that asked me')['say'])
        self.assertNotIn('focus', b.board('Yes'))
        self.assertFalse(b.sent)

    def test_missing_choices_still_need_a_name(self):
        self.play([('What needs attention?', 'Colors'), ('The second one', 'Which chat'),
                   ('Yes go ahead', 'Which chat'), ('Colors', 'Talk'), ('Cancel', 'Cancelled')])

    def test_yes_with_a_second_recipient_is_not_a_delivery(self):
        self.play([('Tell Launch to check the build', 'Send'),
                   ('Yes and tell Garden to check the tests', 'Send'),
                   ('Cancel', 'Cancelled'), ('Thanks', 'help')])

    def test_no_name_to_guess_after_a_changed_subject(self):
        self.play([('Which chats are running?', 'Launch'), ('Where did we discuss tulips?', 'Which chat'),
                   ('That one', 'Which chat'), ('Cancel', 'Cancelled')])
        self.play([('What is running?', 'Launch'), ('Which computers are online?', 'Online'),
                   ('That one', 'Which chat'), ('Cancel', 'Cancelled')])
        self.play([('Open Launch', 'Talk'), ('Find Garden', 'Talk to Garden'),
                   ('The other one', 'Which chat'), ('Cancel', 'Cancelled')])
        self.play([('Who needs me?', 'Colors'), ('Go back', 'board'),
                   ('This one', 'Which chat'), ('Cancel', 'Cancelled')])

    def test_topic_and_destination_are_separate(self):
        self.play([('New chat', 'work on'), ('On the laptop', 'work on'), ('With Codex', 'work on'),
                   ('Look for broken links', 'Laptop'), ('No wait', 'Laptop'),
                   ('Read that again', 'Laptop'), ('yes', 'On it')],
                  [('laptop', 'codex', 'Look for broken links')])
        self.play([('Tell Launch to retry', 'Send'), ('Start a chat', 'work on'),
                   ('Check prices', 'new chat'), ('Cancel', 'Cancelled')])
        self.play([('Open checkout', 'Which chat'), ('New chat', 'work on'),
                   ('On the office', 'work on'), ('Run tests', 'Which computer'), ('Cancel', 'Cancelled')])

    def test_messages_that_sound_like_controls(self):
        for text in ('Stop after this file', 'Stop running tests', 'Stop the animation', 'Stop when it passes',
                     'Stop the spinner when it fails', 'Stop calling that function',
                     'Switch to dark mode', 'Please stop showing the alert'):
            self.play([('Open Launch', 'Talk'), ('yes', 'Talking'),
                       ('Which computers are online?', 'Laptop'), (text, 'On it')], [('a', text)])

    def test_explicit_replacement_and_tap(self):
        self.play([('Fix login', 'new chat'), ('Start a chat on Laptop to check prices', 'Laptop'),
                   ('yes', 'On it'), ('Go back', 'board')], [('laptop', None, 'check prices')])
        for answer in ('allow once', 'deny', 'approve it'):
            self.play([('Open Launch', 'Talk'), ('yes', 'Talking'), (answer, 'Tap'),
                       ('yes', 'Nothing pending')])

    def test_start(self):
        for start, agent, name, topic, agreement in [
            ('Start a chat', None, 'Claude Code', 'Plan a garden', 'Sure'),
            ('New chat with Codex', 'codex', 'Codex', 'Review my changes', 'Okay'),
            ('Start a new OpenCode chat', 'opencode', 'OpenCode', 'Write a test', 'Go ahead'),
            ('Create a Copilot chat', 'copilot', 'GitHub Copilot', 'Compare these ideas', 'Yes'),
            ('Open another Antigravity chat', 'antigravity', 'Antigravity', 'Find the bug', 'Please do'),
        ]:
            with self.subTest(start=start):
                self.play([(start, 'work on'), ('Who needs me?', 'Colors'), (topic, name),
                           (agreement, 'On it'), ('Never mind', 'may still be running')],
                          [('desk', agent, topic)])

    def test_free_computer(self):
        for place, phrase in [('Away', "Sure, whatever's free"), ('Office', 'Whichever is available'),
                              ('Library', 'Whatever computer is free'), ('Mobile', 'Whichever one is free'),
                              ('Tablet', 'Yes, whatever’s available')]:
            with self.subTest(place=place):
                self.play([('Start a Codex chat on ' + place + ' to run lint', 'computer'),
                           (phrase, 'Codex'), ("What's running?", 'Launch'), ('yes', 'On it')],
                          [('desk', 'codex', 'run lint')])

    def test_switch_and_return(self):
        for status, fragment, message in [
            ("What's running?", 'Launch', 'Stop editing the tests'),
            ("Who's waiting on me?", 'Colors', 'Open the file'),
            ('Which chats have finished?', 'Garden', 'Please stop trying that'),
            ('What needs my attention?', 'Colors', 'Tell me how to fix this'),
            ('Anything running?', 'Launch', 'Open the folder with the logs'),
        ]:
            with self.subTest(message=message):
                self.play([('Open Launch', 'Talk'), ('yes', 'Talking'), ('Switch to Max', 'Talk'),
                           ('yes', 'Talking'), (status, fragment), (message, 'On it'),
                           ('Go back', 'board'), ('Talk to Launch', 'Talk'), ('yes', 'Talking'),
                           ('Check it again', 'On it')], [('x', message), ('a', 'Check it again')])

    def test_interrupt(self):
        for command, question, addition in [
            ('Tell Launch to retry', 'Send', 'with logging'),
            ('Ask Launch to retry', 'Send', 'and run lint'),
            ('Message Launch saying retry', 'Send', 'in debug mode'),
            ('Send to Launch that retry', 'Send', 'on Friday'),
            ('Please tell Launch to retry', 'Send', 'and check the build'),
        ]:
            with self.subTest(command=command):
                self.play([(command, question), ('~yes', question), ('Say that again', question),
                           ('~' + addition, 'Added'), ('yes', 'On it'), ('Who needs me?', 'Colors')],
                          [('a', 'retry\n' + addition)])

    def test_change_of_mind(self):
        for proposal, fragment in [('Tell Missing to retry', 'Which chat'), ('Open Lunch', 'Which chat'),
                                   ('Start a chat on Away to retry', 'computer'), ('Stop Launch', 'Stop work'),
                                   ('Start a chat about gardening', 'Start')]:
            with self.subTest(proposal=proposal):
                self.play([(proposal, fragment), ('Actually, open Max', 'Talk to Max'),
                           ('yes', 'Talking'), ('Show the results', 'On it')], [('x', 'Show the results')])

    def test_cancel_and_tap(self):
        for cancel in ['I changed my mind', 'No thanks', 'Scratch that', 'Forget it', 'Never mind']:
            with self.subTest(cancel=cancel):
                self.play([('Tell Launch to retry', 'Send'), (cancel, 'Cancelled'), ('yes', 'Nothing pending'),
                           ('What is Colors asking?', 'Tap'), ('Answer Colors with allow', 'Tap')])

    def test_stop_confirmation_belongs_to_one_turn(self):
        board = setup()
        self.assertIn('stop and the chat name', board.board('Stop')['say'])
        board.rows[0]['turn_started'] = 100
        proposal = board.board('Stop Launch')
        board.rows[0]['turn_started'] = 200
        self.assertIn('changed', board.board('yes', proposal['ticket'])['say'])
        self.assertFalse(board.sent)
        again = board.board('Stop Launch')
        self.assertIn('Stop requested', board.board('yes', again['ticket'])['say'])

    def test_decline_after_opening_is_not_dictation(self):
        board = setup()
        proposal = board.board('Open Launch')
        follow = board.board('yes', proposal['ticket'])
        self.assertIn('Cancelled', board.board('No, thanks.', follow['ticket'])['say'])
        self.assertFalse(board.sent)

    def test_any_clear_yes_stops_the_named_chat(self):
        for line in ('sure', 'Uh, yes.', 'yeah go ahead', 'absolutely'):
            board = setup()
            proposal = board.board('Stop Launch')
            self.assertIn('Stop requested', board.board(line, proposal['ticket'])['say'], line)
        board = setup()
        proposal = board.board('Stop Launch')
        again = board.board('sure, if it is done', proposal['ticket'])
        self.assertNotIn('Stop requested', again['say'])
        self.assertEqual(again['choices'], proposal['choices'])

    def test_stop(self):
        for uncertain in ['Maybe', 'Yes but wait', 'Not sure']:
            with self.subTest(uncertain=uncertain):
                self.play([('Stop Launch', 'Stop work'), (uncertain, 'Stop work'), ('~yes', 'Stop work'),
                           ('What is running?', 'Launch'), ('yes', 'Stop requested'), ('yes', 'Nothing pending')],
                          [('a', 'voice')])

    def test_read_and_resume(self):
        for text, expected in [('Do **not** read this aloud. Hidden.', 'Check the reply'),
                               ('Do not read\nthis aloud. Hidden.', 'Check the reply'),
                               ('Your password is. Bluebird.', 'Check the reply'),
                               ('PIN:\n1234.', 'Check the reply'),
                               ('Do not say this out loud. Hidden.', 'Check the reply'),
                               ('Ready. But do not deploy. Tests failed.', "Ready. But there's more to it in the chat."),
                               ('The helper is private now. It works.', 'The helper is private now. It works.'),
                               ('One. Two. Three.', 'The rest is in the chat'),
                               ('Ready? Continue?', 'The rest is in the chat'),
                               ('Tests passed. Deploy next?', 'Deploy next?')]:
            with self.subTest(text=text):
                def prepare(board):
                    board.get = lambda path: dict(items=[dict(k='text', text=text)])
                self.play([('What did Launch say?', expected), ('Open', 'Which chat'),
                           ('Max', 'Talk to Max'), ('yes', 'Talking'), ('Back to the board', 'board')],
                          prepare=prepare)

    def test_job_cannot_redirect_a_watch_or_follow_up(self):
        for words in ('', 'Check the build'):
            board = setup()
            board.post = lambda *args, **kw: dict(ok=True, job='job')
            board.job = lambda *args: dict(machine='desk', state='done', sid='x')
            offer = board.board('Tell Launch to retry')
            watch = board.board('yes', offer['ticket'])
            result = board.board(words, watch['ticket'])
            self.assertTrue(result['keep'])
            self.assertNotIn('ticket', result)
            self.assertNotIn('focus', result)

    def test_offline_default_does_not_move_the_folder(self):
        board = setup()
        defaults = dict(machine='away', folder='private', agent='codex')
        pick = board.say('Explain the build', op='board', defaults=defaults)
        self.assertIn('computer', pick['say'])
        offer = board.say('Laptop', op='board', defaults=defaults, ticket=pick['ticket'], heard=True)
        self.assertIn('Laptop', offer['say'])
        self.assertFalse(board.sent)
        board.board('yes', offer['ticket'])
        self.assertEqual(board.sent, [dict(machine='laptop', agent='codex', folder='',
                                           prompt='Explain the build' + SPOKEN)])

    def test_free_computer_does_not_override_a_stop_or_skip_a_new_destination(self):
        board = setup()
        stop = board.board('Stop Launch')
        board.board("Sure, whatever's free", stop['ticket'])
        self.assertFalse(board.sent)
        offer = board.board('Start a chat on Laptop to check lint')
        moved = board.board("Sure, whatever's free", offer['ticket'])
        self.assertIn('desk', moved['say'])
        self.assertFalse(board.sent)
        board.board('yes', moved['ticket'])
        self.assertEqual(board.sent[0]['machine'], 'desk')

    def test_walking_references(self):
        for status, reference, title, goodbye in [
            ('What needs me?', 'That one', 'Colors', 'Thanks'),
            ('What’s running?', 'Take me to that one', 'Launch', 'Good evening'),
            ('Who just finished?', 'Open that one', 'Garden', 'Thank you'),
            ('What’s waiting?', 'The one that asked me something', 'Colors', 'Are you there'),
            ('What’s going on?', 'The one that asked', 'Colors', 'Hi there'),
            ('Anything running?', 'Number one', 'Launch', 'How are you'),
            ('What needs my attention?', 'Switch to this one', 'Colors', 'Hello'),
            ('What’s done?', 'One', 'Garden', 'Thanks'),
            ('Any questions?', 'Open the one that asked me', 'Colors', 'Thank you'),
            ('Which chats are busy?', 'Um, that one', 'Launch', 'Good morning'),
        ]:
            with self.subTest(reference=reference):
                self.play([(status, 'desk'), (reference, 'Talk to ' + title),
                           ('Yes but wait', 'Talk'), ('Cancel', 'Cancelled'), (goodbye, 'help')])

    def test_walking_corrections(self):
        def pair(board):
            board.rows[-1].update(status='busy')

        for pick, correction, expected in [
            ('Number two', 'Wait, no, the other one', 'Launch'),
            ('2', 'No, the first one', 'Launch'),
            ('The second one', 'Sorry, the other one', 'Launch'),
            ('Two', 'I mean the first one', 'Launch'),
            ('Too', 'The other one', 'Launch'),
            ('The first one', 'Wait, the second one', 'Garden'),
            ('1', 'No, number two', 'Garden'),
            ('Number 1', 'Actually, the other one', 'Garden'),
            ('Open the first one', 'Switch to the other one', 'Garden'),
            ('Take me to the first one', 'I meant the second one', 'Garden'),
        ]:
            with self.subTest(pick=pick):
                self.play([('What’s running?', 'Garden'), (pick, 'Talk'), (correction, 'Talk to ' + expected),
                           ('Yes', 'Talking to ' + expected), ('Go back', 'board')], prepare=pair)

    def test_walking_search(self):
        def login(board):
            board.rows[0]['last_prompt'] = 'Fix the login bug'
            board.rows[2]['last_prompt'] = 'Check the login form'

        for words, choice, name in [
            ('Where did we fix the login bug?', 'The first one', 'Launch'),
            ('Find the login chat', 'Max', 'Max'),
            ('Which chat did I fix login in?', 'Number 2', 'Max'),
            ('Search my chats for login', 'Launch on desk', 'Launch'),
            ('Find the chat about login', 'The second one', 'Max'),
            ('Show me that conversation about login', 'One', 'Launch'),
            ('Where was the chat about login?', 'The first one', 'Launch'),
            ('In which chat did we fix login?', 'Number two', 'Max'),
            ('Look for my chat about login', 'Max on desk', 'Max'),
            ('Find login', 'Launch', 'Launch'),
        ]:
            with self.subTest(words=words):
                self.play([(words, 'Launch on desk or Max'), (choice, 'Talk to ' + name),
                           ('Where did we plant the garden?', 'Talk to Garden'), ('No', 'Cancelled')], prepare=login)

    def test_walking_change_of_subject(self):
        for first, detail, next_words, next_detail in [
            ('Open Launch and then tell Max to wait', 'one at a time', 'Open Max', 'Talk'),
            ('Stop Launch and open Max', 'one at a time', 'Stop Launch', 'Stop work'),
            ('Tell Launch to run lint and tell Max to run tests', 'one at a time', 'Open Launch', 'Talk'),
            ('Ask Launch to check it then ask Max to retry', 'one at a time', 'Find Max', 'Talk'),
            ('Tell Launch to start and stop Max', 'one at a time', 'Find Launch', 'Talk'),
            ('Where did we discuss zebras?', 'Which chat', 'Go to Garden', 'Talk'),
            ('The last thing I started', 'Which chat', 'Open Mat', 'Talk'),
            ('That one', 'Which chat', 'Open Map', 'Which chat'),
            ('What about the laptop?', 'new chat', 'Yes but wait', 'new chat'),
            ('Which chat is stuck?', 'new chat', 'Maybe', 'new chat'),
        ]:
            with self.subTest(first=first):
                self.play([('Hey, are you there?', 'help'), (first, detail), (next_words, next_detail),
                           ('Never mind', 'Cancelled'), ('Thank you', 'help')])

    def test_work_with_and_without_helper(self):
        for helper in (False, True):
            for words in (
                'I want to fix the computer vision script',
                "can you find out why the build isn't working",
                'help me write replies to the landlord',
                'is the server running out of disk space',
                'find a good board game for four',
                'Find a chat app for two people',
                'Go to the docs and fix the introduction',
                'Look for a chat bot for the team',
            ):
                with self.subTest(helper=helper, words=words):
                    calls = []

                    def prepare(board):
                        board.fleet.snapshot = lambda: dict(machines=[dict(name='desk', online=True,
                            features=['voice_lookup'], sessions=board.rows)])
                        board._call = lambda *args, **kwargs: calls.append(args)

                    self.play([('Hello', 'help'), (words, 'Start a new chat'), ('Yes but wait', 'Start a new chat'),
                               ('Sure', 'On it'), ('Go back', 'board')], [('desk', None, words)],
                              prepare=prepare, helper=helper)
                    self.assertFalse(calls)

    def test_failed_search_offers_a_new_chat_with_the_same_words(self):
        words = 'Where did we fix the login bug?'
        self.play([(words, 'Which chat'), ('New chat', 'Start a new chat'), ('Yes', 'On it'),
                   ('Go back', 'board')], [('desk', None, words)])

    def test_only_shown_choices_and_current_identity(self):
        b = setup()
        b.rows[-1]['status'] = 'busy'
        b.board("What's running?")
        pair = b.board('That one')
        self.assertEqual([x['label'] for x in pair['choices']], ['Launch on desk', 'Garden on desk', 'Cancel'])
        b.rows[-1]['account'] = 'changed'
        self.assertIn('changed', b.board('Number two', pair['ticket'])['say'])
        self.assertFalse(b.sent)

    def test_last_started_is_a_completed_job_not_the_last_opened_chat(self):
        b = setup()
        b.post = lambda *args, **kw: dict(ok=True, job='job')
        b.job = lambda *args: dict(machine='desk', state='done', sid='x')
        offer = b.board('Start a chat to check the price')
        watch = b.board('Yes', offer['ticket'])
        b.board('', watch['ticket'])
        b.board('Open Launch')
        self.assertIn('Talk to Max', b.board('The last thing I started')['say'])
        b.now += 901
        self.assertIn('Which chat', b.board('The last thing I started')['say'])


class BoardGuide(unittest.TestCase):
    question = 'Which of my chats looks stuck?'

    def setUp(self):
        self.b = setup()
        self.b.fleet.snapshot = lambda: dict(machines=[dict(name='desk', online=True,
            features=['voice_lookup'], sessions=self.b.rows)])
        self.b._call = self.call
        self.prompts = []
        self.answer = '{"answer":"Launch is still working."}'

    def call(self, machine, request, timeout):
        if request['verb'] == 'transcript':
            return dict(ok=True, items=[dict(k='text', text='Tests passed.' if request['sid'] == 'a'
                                             else 'Password is bluebird.')])
        self.assertEqual(request['verb'], 'voice_lookup')
        self.prompts.append(request['prompt'])
        return dict(ok=True, text=self.answer)

    def ask(self, text=None, **options):
        return self.b.say(self.question if text is None else text, op='board', helper=True, **options)

    def test_opt_in_rules_privacy_and_reuse(self):
        self.b.rows.append(dict(title='Token bluebird', sid='private', status='idle'))
        self.b.board(self.question)
        self.ask("What's running?")
        self.ask('Which chat knows my password?')
        self.assertFalse(self.prompts)
        self.assertIn('Launch is still working', self.ask()['say'])
        self.ask('Which chats need attention first?')
        self.assertEqual(len(self.prompts), 2)
        self.assertIn('Launch is still working', self.prompts[1])
        self.assertIn('Tests passed', self.prompts[0])
        self.assertNotIn('bluebird', str(self.prompts))
        self.assertNotIn('desk', str(self.prompts))
        self.assertFalse(self.b.sent)

    def test_only_real_open_proposals_and_never_an_execution(self):
        for bad in ('not JSON', '{"answer":"Password is bluebird."}', '{"action":"open","target":true}',
                    '{"action":"open","target":99}', '{"action":"open","target":1,"text":"Hi"}',
                    *('{"action":"%s","target":1}' % kind for kind in ('send', 'start', 'stop', 'allow'))):
            self.answer = bad
            self.assertIn('Start a new chat', self.ask()['say'])
        self.answer = '{"action":"open","target":1}'
        offer = self.ask()
        self.assertTrue(offer['confirm'])
        self.assertNotIn('focus', offer)
        self.assertIn('Talk to Launch', offer['say'])
        self.b.rows[0]['sid'] = 'different'
        self.assertNotIn('focus', self.b.board('yes', offer['ticket']))
        self.assertFalse(self.b.sent)

    def test_named_question_and_order_spoken_by_helper(self):
        self.answer = '{"answer":"Garden finished. Launch is still working."}'
        self.assertIn('Garden finished', self.ask('Why did Launch take so long?')['say'])
        self.assertIn('Talk to Garden', self.b.board('Number one')['say'])
        self.assertFalse(self.b.sent)

    def test_new_work_uses_only_original_words_and_defaults(self):
        self.answer = '{"action":"new"}'
        words = 'Please find the chat about planting tulips.'
        offer = self.ask(words, defaults={'agent': 'codex'})
        self.assertEqual(len(self.prompts), 1)
        self.assertIn('Start a new chat with Codex', offer['say'])
        self.assertTrue(offer['confirm'])
        self.assertEqual(self.b.voice.tickets[offer['ticket']][2]['text'], words)
        self.assertFalse(self.b.sent)
        self.b.board('Yes', offer['ticket'])
        self.assertEqual(self.b.sent[0]['prompt'].removesuffix(SPOKEN), words)

    def test_previous_turn_is_not_the_current_answer(self):
        call = self.b._call
        def changed(machine, request, timeout):
            if request['verb'] == 'transcript':
                return dict(items=[dict(k='text', text='Previous turn.'), dict(k='user', text='New request')])
            return call(machine, request, timeout)
        self.b._call = changed
        self.ask()
        self.assertTrue(self.prompts)
        self.assertNotIn('Previous turn', self.prompts[0])

    def test_private_titles_and_replies_stay_out(self):
        self.b.rows.append(dict(title='Passwords bluebird', sid='secret', status='idle'))
        self.b.rows[0]['title'] = 'Recovery phrase bluebird'
        self.ask()
        self.assertTrue(self.prompts)
        self.assertNotIn('bluebird', str(self.prompts))

    def test_device_cannot_collect_another_devices_lookup(self):
        from unittest.mock import patch
        with patch.object(self.b.voice, 'ask_guide'), patch('voice.LOOKUP_CUE', 0), patch('voice.threading.Timer'):
            result = self.ask()
        try:
            token = result['ticket']
            other = self.b.voice.turn(dict(session='b'*24, text='', op='board', helper=True, ticket=token),
                                      'desktop', 'local', 'app')
            self.assertNotIn('ticket', other)
            self.assertTrue(self.ask('', ticket=token)['looking'])
            self.assertIn('Cancelled', self.ask('cancel', ticket=token)['say'])
        finally:
            self.b.voice.guide.release()

    def test_failed_worker_start_releases_the_guide(self):
        from unittest.mock import patch
        with patch('voice.threading.Thread.start', side_effect=RuntimeError):
            self.assertIn('Start a new chat', self.ask()['say'])
        self.assertFalse(self.b.voice.lookups)
        self.assertIn('Launch is still working', self.ask()['say'])

    def test_no_answer_about_a_replaced_chat(self):
        call = self.b._call
        def replace(machine, request, timeout):
            if request['verb'] == 'voice_lookup':
                self.b.rows[0]['sid'] = 'other'
            return call(machine, request, timeout)
        self.b._call = replace
        self.assertIn('list changed', self.ask()['say'])
        self.assertFalse(self.b.sent)

    def test_busy_and_unavailable_keep_the_request(self):
        with self.b.voice.guide:
            self.assertIn('Start a new chat', self.ask()['say'])
        self.b.fleet.snapshot = lambda: dict(machines=[dict(name='desk', online=True, sessions=self.b.rows)])
        self.assertIn('Start a new chat', self.ask()['say'])
        self.assertFalse(self.prompts)
        self.assertFalse(self.b.sent)

    def test_late_or_interrupted_lookup(self):
        from unittest.mock import patch
        for interrupt in (True, False):
            with patch.object(self.b.voice, 'ask_guide'):
                with patch('voice.LOOKUP_CUE', 0), patch('voice.threading.Timer'):
                    result = self.ask()
                self.assertEqual(result['say'], 'Let me look.')
                ticket = result['ticket']
                job = next(iter(self.b.voice.lookups.values()))
                self.assertTrue(self.ask('', ticket=ticket)['looking'])
                if not interrupt:
                    self.b.now += 12
                line = self.ask("What's running?" if interrupt else '', ticket=ticket)
                self.assertIn('Launch' if interrupt else 'Start a new chat', line['say'])
                if not interrupt:
                    self.assertEqual(self.b.voice.tickets[line['ticket']][2]['text'], self.question)
                self.assertTrue(job['cancelled'].is_set())
                self.b.voice.guide.release()
                self.assertNotIn('focus', self.ask('', ticket=ticket))
        self.assertFalse(self.b.sent)


# 01-20. From a walk. A tilde means the person spoke over Switchboard.
WALK = [
    ("What's going on right now?", "Launch"),
    ("What's still running?", "Launch"),
    ("Who's working right now?", "Launch"),
    ("Is anything running?", "Launch"),
    ("What are we working on?", "Launch"),
    ("Does anything need me?", "Colors"),
    ("Anybody waiting on me?", "Colors"),
    ("Did anyone ask me anything?", "Colors"),
    ("What needs an answer?", "Colors"),
    ("What's waiting for me?", "Colors"),
    ("What's done?", "Garden"),
    ("Did anything finish?", "Garden"),
    ("What's finished so far?", "Garden"),
    ("What just finished?", "Garden"),
    ("Which chats are done?", "Garden"),
    ("Can you tell me what's running?", "Launch"),
    ("Could you tell me who needs me?", "Colors"),
    ("Hey, what's running?", "Launch"),
    ("Um, what needs my attention?", "Colors"),
    ("What's running at the moment?", "Launch"),
]

# 21-40. Device scripts. The Swift and Rust turn tests drive the audio events.
# 21 Talk to Launch / yes / start with the tests / reply begins / uh, wait / use the small suite.
# 22 Reply begins / mm-hm / reply continues / stop / work stops once.
# 23 Reply begins / a door slams / no words / volume returns.
# 24 Reply begins / hold on / pause / I meant the other branch.
# 25 Working / are you still there / hear status / keep listening.
# 26 Working / stop working / repeated final recognition / one stop.
# 27 Working / stop changing the theme / preserve the entire instruction.
# 28 Dictate for ten minutes / short pauses / finish / one message.
# 29 Take your time / dictate for twenty minutes / long pauses / send once.
# 30 Use red, no, I mean blue / keep the correction with the request.
# 31 First fix the tests and / pause / then show me the diff.
# 32 Wait while I think / pause / actually use the existing file.
# 33 A question arrives mid-dictation / finish speaking / keep the answer.
# 34 A permission arrives / yes / wait for a tap.
# 35 A purchase comes up / go ahead / wait for a tap.
# 36 A deletion comes up / yes / wait for a tap.
# 37 Leave plan mode / sure / wait for a tap.
# 38 Lock the phone during dictation / unlock / finish the same thought.
# 39 Call interrupts a sentence / resume / keep the first half.
# 40 Return to the board / start a chat / correct the task / confirm once.
