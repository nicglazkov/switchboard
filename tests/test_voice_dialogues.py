"""Whole board conversations. Carry only the ticket the app actually received."""
import re
import unittest

from tests.test_voice_words import setup
from tests.test_voice import SPOKEN


class BoardDialogues(unittest.TestCase):
    def play(self, turns, expected=(), prepare=None):
        board = setup()
        if prepare:
            prepare(board)
        self.assertTrue(4 <= len(turns) <= 10)
        ticket = None
        for words, fragment in turns:
            heard = not words.startswith('~')
            request = dict(session='a'*24, text=words.lstrip('~'), op='board', ticket=ticket, heard=heard)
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

    def test_follow_up_needs_a_name(self):
        self.play([('What needs attention?', 'Colors'), ('The first one', 'Which chat'),
                   ('Yes go ahead', 'Which chat'), ('Colors', 'Talk'), ('Cancel', 'Cancelled')])
        self.play([('Open checkout', 'Which chat'), ('Send a message', 'Which chat'),
                   ('Actually make that blue', 'Which chat'), ('Send it', 'Which chat'),
                   ('Garden', 'Talk'), ('Cancel', 'Cancelled')])
        self.play([("What’s waiting?", 'Colors'), ('Read the first one', 'Which chat'),
                   ('Allow it once', 'Tap'), ('Deny it', 'Tap'), ('Skip it', 'Nothing pending')])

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
        for text in ('Stop the spinner when it fails', 'Stop calling that function',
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

    def test_stop(self):
        for uncertain in ['Sure', 'Maybe', 'Yes but wait', 'Go ahead', 'Okay']:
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
