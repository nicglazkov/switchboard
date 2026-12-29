"""Counted calls exercise the public board entry point, including silent polls."""
import itertools
import threading
import time
import unittest

from tests.test_voice_words import setup
from server import HttpError


CHECKS = (
    "Let's check on how things are with {}", "How is {} going?", "What's up with {}?",
    "Take me to {}", "I want to talk to {}", "Check in on {}",
    "Oh, uh, let's just check on how things are with {} real quick",
    "Hey, could we check on {} please?", "How's {} doing?", "Can you open {}?",
    "What is happening with {}?", "How are things with {}?", "Well, let's see how it's going with {}",
    "I was wondering if we could talk to {}", "Okay, so what's going on with {} right now?",
    "Um, could you just take me to {} for me?",
)


def say(board, words, ticket=None, **kw):
    return board.say(words, op='board', counts=True, heard=True, ticket=ticket, **kw)


class CountedCalls(unittest.TestCase):
    def announcement(self, result):
        self.assertTrue(result.get('confirm') and result.get('ticket') and result.get('go'), result)
        self.assertEqual(result['go']['after'], 3)
        self.assertLessEqual(len(result['go']['title'].split()), 5)
        self.assertLessEqual(len(result['go']['detail']), 60)
        self.assertLessEqual(len(result['say'].split()), 12)
        self.assertNotIn('?', result['say'])
        return result['ticket']

    def test_other_project_needs_a_destination_before_counting(self):
        b = setup()
        b.projects[0].update(name='Windy', copies=[dict(machine='desk', folder='weather')])
        words = 'How is the other project going?'
        question = say(b, words)
        self.assertEqual(question['say'], 'Which project?')
        self.assertNotIn('go', question)
        self.assertNotIn('focus', question)
        token = self.announcement(say(b, 'Windy', question['ticket']))
        self.assertFalse(b.sent)
        say(b, 'yes', token, auto=True)
        self.assertEqual([x['folder'] for x in b.sent], ['weather'])
        self.assertTrue(b.sent[0]['prompt'].startswith(words))

    def test_check_ins(self):
        for line, name, scene in itertools.product(CHECKS, ("Windy", "Wendy", "Windy's", "win dee"),
                                                   ('one', 'two', 'project', 'none')):
            words = line.format(name)
            with self.subTest(words=words, scene=scene):
                b = setup()
                if scene in ('one', 'two'):
                    b.rows[0]['title'] = 'Windy'
                if scene == 'two':
                    b.rows.append(dict(b.rows[0], sid='another'))
                if scene == 'project':
                    b.projects[0].update(name='Windy', copies=[dict(machine='desk', folder='weather')])
                r = say(b, words)
                if scene == 'one':
                    self.assertEqual(r.get('focus'), dict(machine='desk', sid='a'), r)
                    self.assertIn('working', r['say'])
                    self.assertNotIn('go', r)
                elif scene == 'two':
                    self.assertNotIn('go', r)
                    self.assertTrue(r.get('choices') and r['say'].endswith('?'), r)
                    self.assertNotIn('focus', r)
                else:
                    token = self.announcement(r)
                    say(b, 'yes', token, auto=True)
                    self.assertEqual(b.sent[0]['folder'], 'weather' if scene == 'project' else '')
                    self.assertTrue(b.sent[0]['prompt'].startswith(words))

    def test_ties_aliases_and_waiting(self):
        b = setup()
        b.rows[0].update(folder='atlas')
        self.assertEqual(say(b, 'Check on Atlas')['focus']['sid'], 'a')
        b.rows[0].update(folder='work/gardenia')
        self.assertEqual(say(b, 'Check on Gardenia')['focus']['sid'], 'a')
        self.assertIn('Waiting', say(b, 'Open Colors')['say'])
        b.rows[0].update(title='Windy')
        b.rows[-1].update(title='Wandy')
        r = say(b, 'Check on Wendy')
        self.assertTrue(r.get('choices'), r)
        self.assertNotIn('go', r)
        self.assertNotIn('focus', r)
        self.assertEqual(say(b, 'Open Windy')['focus']['sid'], 'a')

    def test_changed_board_and_sign_in(self):
        b = setup()
        board = b.fleet.snapshot()
        b.fleet.snapshot = lambda: board
        m = board['machines'][0]
        token = self.announcement(say(b, 'Tell Launch to retry'))
        m.update(online=False)
        self.assertNotIn('go', say(b, 'yes', token, auto=True))
        self.assertNotIn('go', say(b, 'Tell Launch to retry'))
        m.update(online=True, agent_setup=dict(claude=dict(signed_in=False)))
        self.assertNotIn('go', say(b, 'Write the release notes'))
        m['agent_setup'] = {}
        b.check_folder = lambda *args, **kw: None
        b._call = lambda *args, **kw: dict(accounts=[dict(signed_in=False)])
        b._account_need = lambda account: 'sign_in'
        token = self.announcement(say(b, 'Write the release notes'))
        self.assertIn('sign-in', say(b, 'yes', token, auto=True)['say'])
        self.assertFalse(b.sent)

    def test_eighty_wishes(self):
        for start, subject in itertools.product(
                ('Review', 'Summarize', 'Improve', 'Please explain', 'Compare', 'Rewrite', 'Document',
                 'Help me understand', 'Double check',
                 'I was thinking on my walk today and I know this will take a while but when you get a chance '
                 'could you look over all of our notes from yesterday and write me a clear explanation of'),
                ('the login screen', 'yesterday’s changes', 'the release notes', 'the blue theme',
                 'those two mockups', 'the build settings', 'the latest patch', 'our deployment plan')):
            words = f'{start} {subject}.'
            with self.subTest(words=words):
                self.announcement(say(setup(), words))

    def test_corrections_replace_tickets(self):
        b = setup()
        old = self.announcement(say(b, 'Review the colors'))
        for words, detail in [('on the Laptop instead', 'Laptop'), ('use Codex', 'Codex'),
                              ('no, the other one', 'desk'), ('Which computer?', 'desk')]:
            r = say(b, words, old)
            new = self.announcement(r)
            self.assertIn(detail, r['go']['detail'])
            self.assertNotEqual(old, new)
            say(b, 'yes', old, auto=True)
            self.assertFalse(b.sent)
            old = new
        say(b, 'yes', old, auto=True)
        say(b, 'yes', old, auto=True)
        self.assertEqual(len(b.sent), 1)
        self.assertEqual(b.sent[0]['agent'], 'codex')

    def test_topic_replaces_the_original_and_retires_its_count(self):
        b = setup()
        old = self.announcement(say(b, 'Start a chat about hiking'))
        new = self.announcement(say(b, 'Change the topic to home repairs', old))
        self.assertNotEqual(old, new)
        say(b, 'yes', old, auto=True)
        self.assertFalse(b.sent)
        say(b, 'yes', new, auto=True)
        self.assertEqual(len(b.sent), 1)
        self.assertTrue(b.sent[0]['prompt'].startswith('home repairs'))
        self.assertNotIn('hiking', b.sent[0]['prompt'])

    def test_clear_yes_and_interruptions(self):
        for words in ('no', 'cancel', 'never mind', 'stop', 'wait', 'hold on', 'approve', 'maybe'):
            b = setup()
            token = self.announcement(say(b, 'Tell Launch to retry'))
            self.assertNotIn('go', say(b, words, token))
            say(b, 'yes', token, auto=True)
            self.assertFalse(b.sent, words)
        for words in ('yes', 'go', 'sure', 'go ahead', 'absolutely'):
            b = setup()
            token = self.announcement(say(b, 'Stop Launch'))
            say(b, words, token)
            self.assertEqual([x['sid'] for x in b.sent], ['a'], words)

    def test_small_talk_never_starts_a_chat(self):
        for words in ("How's it going?", "How is everything?", "How's everything going?", "How's everyone doing?", 'Open settings',
                      'See you', "What's up?", 'How are you?', "What's up with you?", 'Look good', 'Check my chats', "How's work going?"):
            with self.subTest(words=words):
                self.assertNotIn('go', say(setup(), words))

    def test_holding_keeps_the_request(self):
        for words in ('wait', 'hold on', 'one second'):
            b = setup()
            token = self.announcement(say(b, 'Tell Launch to retry'))
            r = say(b, words, token)
            self.assertEqual(r['ticket'], token)
            say(b, 'yes', token, auto=True)
            self.assertFalse(b.sent, 'the clock starts nothing now')
            say(b, 'yes', token)
            self.assertEqual(len(b.sent), 1, words)

    def test_ordinary_work_about_removing_things_still_counts(self):
        for words in ('Remove the old header from the page', 'Tell Launch to remove the old header', 'Delete the unused test files',
                      'Add a button that will allow dark mode'):
            with self.subTest(words=words):
                self.announcement(say(setup(), words))

    def test_a_late_check_never_costs_a_start(self):
        b = setup()

        def lost(*args, **kw):
            raise OSError()

        b.check_folder = b._call = lost
        b._account_need = lambda account: None
        token = self.announcement(say(b, 'Write the release notes'))
        say(b, 'yes', token, auto=True)
        self.assertEqual(len(b.sent), 1)

    def test_no_automatic_answer_to_an_ordinary_question(self):
        b = setup()
        for r in [b.say('Tell Launch to retry', op='board'), say(b, 'Tell Launch to delete old files'),
                  say(b, 'New chat')]:
            self.assertNotIn('go', r)
        r = b.say('Tell Launch to retry', op='board')
        self.assertEqual(say(b, 'yes', r['ticket'], auto=True)['say'], r['say'])
        self.assertNotIn('go', say(b, 'Tell Colors to retry'))
        self.assertNotIn('go', say(b, 'Allow once'))
        self.assertFalse(b.sent)

    def test_wake_switch_model_and_send(self):
        b = setup()
        b.models_view = lambda query: dict(models=[dict(id='mini', label='Mini')])
        for words in ('Switch to Launch', 'Wake Garden', 'Switch Launch to Mini', 'Tell Launch to retry'):
            ticket = self.announcement(say(b, words))
            say(b, 'yes', ticket, auto=True)
        self.assertEqual([x['sid'] for x in b.sent], ['g', 'a', 'a'])
        self.assertEqual(b.sent[1]['model'], 'mini')

    def test_focus_after_start(self):
        b = setup()
        b.post = lambda *args, **kw: dict(ok=True, job='start')
        b.job = lambda *args: dict(machine='desk', sid='fresh', state='done')
        token = self.announcement(say(b, 'Check on Windy'))
        watch = say(b, 'yes', token, auto=True)
        self.assertTrue(watch.get('started') and watch.get('watch'))
        b.rows.append(dict(title='Windy', sid='fresh', status='busy'))
        self.assertEqual(say(b, '', watch['ticket'])['focus']['sid'], 'fresh')

    def test_live_call_gets_the_finished_start_before_the_row(self):
        b = setup()
        starts = []

        def start(*args, **kw):
            starts.append(True)
            return dict(ok=True, job='new')

        b.post = start
        b.job = lambda *args: dict(machine='desk', sid='fresh', state='done')
        ticket = self.announcement(say(b, 'Check on Windy'))
        watch = say(b, 'yes', ticket, auto=True)
        result = say(b, '', watch['ticket'], live=True)
        self.assertEqual(result.get('focus'), dict(machine='desk', sid='fresh'))
        self.assertTrue(result.get('started'))
        self.assertFalse(result.get('watch'))
        say(b, '', watch['ticket'], live=True)
        self.assertEqual(len(starts), 1)

    def test_message_job_is_not_a_new_chat(self):
        b = setup()
        b.post = lambda *args, **kw: dict(ok=True, job='delivery')
        ticket = self.announcement(say(b, 'Tell Launch to retry'))
        watch = say(b, 'yes', ticket, auto=True)
        self.assertTrue(watch.get('watch'), watch)
        self.assertFalse(watch.get('started'))

    def test_silent_computer_and_failure_poll(self):
        b = setup()
        release = threading.Event()
        started = threading.Event()

        def check(*args, **kw):
            started.set()
            release.wait(2)
            raise HttpError(409, 'trust')

        b.check_folder = check
        try:
            for words in ("What's running?", 'Open Launch', 'Review the colors'):
                start = time.monotonic()
                r = say(b, words, helper=True)
                self.assertLess(time.monotonic() - start, .1, words)
            token = self.announcement(r)
            self.assertTrue(started.wait(1))
            self.assertEqual(self.announcement(say(b, '', token)), token)
        finally:
            release.set()
        for _ in range(100):
            r = say(b, '', token)
            if 'go' not in r:
                break
            time.sleep(.01)
        self.assertIn('folder', r['say'])
        say(b, 'yes', token, auto=True)
        self.assertFalse(b.sent)
