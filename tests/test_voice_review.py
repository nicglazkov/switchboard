"""Independent spoken examples for the board."""
import unittest

REQUESTS = """Tell Cedar to check the logs
Hey, tell Cedar to check the logs
Please tell Cedar to leave it alone
Ask Cedar to fix the red button
Tell Cedar that never mind
Tell Cedar to stop changing the tests
Tell Cedar to stop
Tell Cedar to stop working
Ask Cedar to stop the server
Tell Cedar to say that again
Tell Cedar to check what is running
Ask Cedar what is running
Tell Cedar to open Birch
Tell Cedar that stop means wait
Send to Cedar that I'm done
Message Cedar saying what did it say
Tell Cedar to please don't change it
Tell Cedar to uh leave it there
Tell Cedar to actually make it blue
Tell Cedar to do it, no, don't
Tell Cedar to use Birch instead
Tell Cedar to fix it in Birch
Tell Cedar to check the file for Birch
Tell Cedar to start a chat about Birch
Tell Cedar to ask Birch to stop
Tell Cedar to remind me to stop
Tell Cedar to tell me what needs me
Tell Cedar to stop, actually keep going
Tell Cedar to fix it, sorry, fix them
Tell Cedar to use the word please
Open Cedar
Please open Cedar
Hey can you open Cedar
Switch to Cedar
Talk to Cedar
Go back
Back to the board
What needs me
Who's waiting for me
Which chats are running
What's running
What is still working
What did it say
Say that again
Never mind
Forget that
No thanks
Stop talking
Stop Cedar
Please stop Cedar
Stop working on Cedar
Can you stop Cedar
Stop the Cedar chat
Stop Cedar please
Stop Cedar and Birch
Stop Cedar or Birch
Stop Cedar, no, Birch
Don't stop Cedar
Stop the other one
Stop whatever is running
Stop Birch
Stop Cedar after the build
Stop Cedar if it hangs
Stop Cedar from deleting files
Stop the tests in Cedar
Start a chat about fixing Cedar
Please start another chat about a bug in Birch
Start a new chat about who is working
Start a chat about how to stop Cedar
Start a chat about never mind
Check the tests in Cedar
Fix the build in Birch
Find out what's running in Cedar
What is Cedar asking
Read the question in Birch
Tell me what Cedar said
Ask me before you stop Cedar
I said tell Cedar to check the logs
Actually tell Birch to leave it alone
Tell Cedar to type yes and then no""".splitlines()


def setup():
    from tests.test_voice_words import setup as fixture
    c = fixture()
    c.rows[:] = [dict(title='Cedar', sid='a', status='busy'), dict(title='Birch', sid='b', status='idle')]
    c.fleet.snapshot = lambda: dict(machines=[dict(name='desk', online=True, sessions=c.rows)])
    return c


class SpokenReview(unittest.TestCase):
    def test_eighty_requests(self):
        self.assertEqual(len(set(REQUESTS)), 80)
        for i, words in enumerate(REQUESTS, 1):
            with self.subTest(number=i, words=words):
                c = setup()
                r = c.board(words)
                self.assertFalse(c.sent)
                self.assertNotIn('could not confirm', r['say'])
                a = c.voice.tickets[r['ticket']][2] if r.get('ticket') else {}
                if i in (7, 8, 49, 50, 51, 52, 53, 54):
                    self.assertTrue(a['stop'])
                    self.assertEqual(a['chat'][:2], ('desk', 'a'))
                    c.board('yes', r['ticket'])
                    self.assertEqual(c.sent, [dict(machine='desk', sid='a', when='voice')])
                elif i <= 30 or i == 80:
                    self.assertEqual(a['chat'][:2], ('desk', 'a'))
                    expected = words.split('Cedar ', 1)[1]
                    for prefix in ('to ', 'that ', 'saying '):
                        if expected.startswith(prefix):
                            expected = expected[len(prefix):]
                            break
                    self.assertEqual(a['text'], expected)
                elif i <= 35:
                    self.assertTrue(a['opening'])
                    self.assertEqual(a['chat'][1], 'a')
                elif i in (55, 56, 60, 62, 63, 64, 65):
                    self.assertEqual(a['target'], 'stop')
                    self.assertNotIn('yes', [o['say'] for o in r['choices']])
                    c.board('yes', r['ticket'])
                    self.assertFalse(c.sent)
                elif 66 <= i <= 70 or 77 <= i <= 79:
                    self.assertIn('new', a)
                    self.assertEqual(a['text'], words.split('about ', 1)[-1])
                elif 71 <= i <= 73:
                    self.assertEqual(a['chat'][1], 'b' if i == 72 else 'a')
                    self.assertEqual(a['text'], words)
                else:
                    lines = {36: 'board', 37: 'board', 38: 'need', 39: 'need', 40: 'Cedar', 41: 'Cedar',
                             42: 'Cedar', 43: 'repeat', 44: 'repeat', 45: 'pending', 46: 'pending',
                             47: 'pending', 48: 'board', 57: 'Birch', 58: 'Nothing stopped', 59: 'Cedar',
                             61: 'Birch', 74: 'Tap', 75: 'Tap', 76: 'Tests passed'}
                    self.assertFalse(a)
                    self.assertIn(lines[i], r['say'])

    def test_stop_rechecks_the_computer_and_the_original_name(self):
        for change in (dict(online=False), dict(slow=True), dict(error='late'), dict(agents_ok=False),
                       dict(stale=True), dict(online=True)):
            c = setup()
            ticket = c.board('Stop Cedar')['ticket']
            other = dict(name='other', online=True, sessions=c.rows) if change.get('online') else None
            computer = dict(name='desk', sessions=c.rows, online=True)
            computer.update(change)
            c.fleet.snapshot = lambda: dict(machines=[computer, other] if other else [computer])
            c.board('yes', ticket)
            self.assertFalse(c.sent)
        for field in ('ask', 'waiting', 'held'):
            c = setup()
            ticket = c.board('Stop Cedar')['ticket']
            c.rows[0][field] = True
            c.board('yes', ticket)
            self.assertFalse(c.sent)

    def test_literal_names_are_not_silently_shortened(self):
        for title, words in [('Uh Cedar', 'Tell Uh Cedar to retry'), ('The Cedar Chat', 'Stop the Cedar chat'),
                             ('Working on Cedar', 'Stop working on Cedar'), ('Chat Cedar', 'Open chat Cedar'),
                             ('Birch, actually Cedar', 'Read the reply in Birch, actually Cedar')]:
            c = setup()
            c.rows.append(dict(title=title, sid='c', status='busy'))
            r = c.board(words)
            self.assertNotIn('ticket', r)
            self.assertNotIn('Tests passed', r['say'])

    def test_follow_up_stays_in_the_open_chat(self):
        for words in ('Please tell me how to stop it', 'Ask me before you change it', 'Start a chat application',
                      'Send me the result', 'Stop changing the tests', 'What needs fixing in this file?'):
            c = setup()
            opened = c.board('yes', c.board('Open Birch')['ticket'])
            c.board(words, opened['ticket'])
            self.assertEqual([(x['sid'], x['text']) for x in c.sent], [('b', words)], words)

    def test_keep_the_entire_request(self):
        for words, expected in [('Please tell me how to stop it.', 'Please tell me how to stop it.'),
                                ('Ask Cedar how to stop', 'how to stop'),
                                ('Tell Cedar to test and open the file', 'test and open the file'),
                                ('Tell Cedar to retry, no, Birch to stop', 'retry, no, Birch to stop'),
                                ('Start a chat about test and open Birch', 'test and open Birch'),
                                ('Tell Cedar to ' + 'Please try it again. ' * 750 + 'Done.',
                                 'Please try it again. ' * 750 + 'Done.')]:
            c = setup()
            ticket = c.board(words)['ticket']
            a = c.voice.tickets[ticket][2]
            self.assertEqual(a['text'], expected)
            self.assertFalse(c.sent)

    def test_polite_stop_during_a_watch_cancels_only_the_watch(self):
        c = setup()
        watch = c.board('yes', c.board('Tell Birch to retry')['ticket'])
        reply = c.board('Please stop', watch['ticket'])
        self.assertNotIn('ticket', reply)
        self.assertNotIn(watch['ticket'], c.voice.tickets)
        self.assertEqual(len(c.sent), 1)

    def test_read_only_a_current_public_answer(self):
        c = setup()
        c.rows[0]['title'] = 'Login code 1234'
        self.assertNotIn('1234', c.board('Who is working?')['say'])
        c.rows[0]['title'] = 'Cedar'
        for items in [[dict(k='text', text='Hidden.'), dict(k='user', text='Next')],
                      [dict(k='text', text='Do not read this aloud. Hidden.')]]:
            c.get = lambda path: dict(items=items)
            self.assertNotIn('Hidden', c.board('What did Cedar say?')['say'])
