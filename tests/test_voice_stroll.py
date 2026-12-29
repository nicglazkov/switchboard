"""Walking conversation corpus. No services or live chats."""
import itertools
import unittest

from tests.test_voice_words import setup


def say(board, words, ticket=None, **kw):
    return board.say(words, op='board', counts=True, heard=True, ticket=ticket, **kw)


class WalkingConversation(unittest.TestCase):
    def test_walk_through_the_counted_board(self):
        # Use a live title, its near spellings, a sleeping chat and an unknown subject.
        prompts = (
            "Hey, what's the latest on {}?", "What's the latest with {}?",
            "Any news from {}?", "So, any updates on {}?", "Any update from {}?",
            "Can we talk to {}?", "Take me back to {} please.", "Could you take me to {}?",
            "How's {} getting on?", "How is {} coming along so far?",
            "How are things with {} today?", "Can we check in on {} again?",
            "Well, how's {} doing right now?", "What's happening with {} today?",
            "Okay, what's up with {}?", "How is it going with {}?",
            "Let's see how it's going with {}.", "Can you check on {} for me?",
            "Would you open {} please?", "Let's check on how things are with {}.",
            "I want to talk to {} again.", "I’d like to check on {}.",
            "What is going on with {}?", "Oh, could we just look at {} real quick?",
            "Hey, how are we doing with {}?",
        )
        seen = set()
        for template, (name, target) in itertools.product(prompts, (
                ('Windy', 'a'), ('Wendy', 'a'), ('win dee', 'a'), ('Garden', 'g'), ('Orchid', None))):
            words = template.format(name)
            seen.add(words)
            with self.subTest(words=words):
                b = setup()
                b.rows[0]['title'] = 'Windy'
                result = say(b, words)
                self.assertFalse(b.sent)
                if target:
                    self.assertEqual(result.get('focus'), dict(machine='desk', sid=target), result)
                    self.assertNotIn('go', result)
                else:
                    self.assertEqual(result.get('go', {}).get('after'), 3, result)
                    self.assertNotIn('focus', result)

        for words in (
                'Write a summary of the morning meeting.', 'Review the checkout flow.',
                'Compare the two new layouts.', 'Draft a note about the delay.',
                'Explain the failing tests.', 'Give me a list of loose ends.',
                'Find the slow part of the import.', 'Make the labels easier to read.',
                'Plan a shorter route home.', 'Summarize the feedback from Friday.'):
            seen.add(words)
            b = setup()
            result = say(b, words)
            self.assertEqual(result.get('go', {}).get('after'), 3, (words, result))
            self.assertFalse(b.sent)

        for words in (
                'See you later.', 'How is your morning going?', 'Hey, are you listening?',
                'How’s your day going?', 'You there?', 'Thanks a lot!', 'Thank you very much.',
                'See you tomorrow.', 'How are you?', 'How is everything going?',
                'Let’s check on', 'Could we check in on the', 'Take me back to',
                'What’s the latest on', 'Any news on', 'I was thinking', 'Let me think',
                'I want to', 'I meant', 'Actually', 'How is the project'):
            seen.add(words)
            b = setup()
            result = say(b, words)
            self.assertNotIn('go', result, words)
            self.assertTrue(result['say'])
            self.assertFalse(b.sent)

        for words in ('Yes, but on the laptop.', 'Okay, use Codex.', 'Sure, with Codex instead.',
                      'Yeah, but use Codex.', 'Yep, on the laptop instead.'):
            seen.add(words)
            b = setup()
            old = say(b, 'Write the meeting notes')['ticket']
            result = say(b, words, old)
            self.assertIn('Laptop' if 'laptop' in words else 'Codex', result.get('go', {}).get('detail', ''), result)
            self.assertNotEqual(old, result['ticket'])
            say(b, 'yes', old, auto=True)
            self.assertFalse(b.sent)
        self.assertGreaterEqual(len(seen), 150)

    def test_held_count_cannot_resume_on_silence_or_a_second_hold(self):
        b = setup()
        ticket = say(b, 'Tell Launch to retry')['ticket']
        for words in ('Wait', 'Hold on', '', 'Give me a second'):
            result = say(b, words, ticket)
            self.assertNotIn('go', result)
            ticket = result['ticket']
            say(b, 'yes', ticket, auto=True)
            self.assertFalse(b.sent)
        say(b, 'go', ticket)
        self.assertEqual(len(b.sent), 1)

    def test_conditions_never_start_the_old_request(self):
        for words in ('Yes, but wait?', 'Sure, if the tests pass?', 'Yes, only after lunch.', 'Okay, but not yet.'):
            b = setup()
            token = say(b, 'Tell Launch to retry')['ticket']
            result = say(b, words, token)
            self.assertNotIn('go', result, words)
            say(b, 'yes', token, auto=True)
            self.assertFalse(b.sent)

    def test_twenty_second_start_is_polled_without_repeating_it(self):
        b = setup()
        calls = []
        def start(*args, **kwargs):
            calls.append(args)
            return dict(ok=True, job='pending')
        b.post = start
        b.job = lambda *args: dict(machine='desk', state='running')
        ticket = say(b, 'Check on Orchid')['ticket']
        watch = say(b, 'yes', ticket, auto=True)['ticket']
        for second in range(20):
            b.now = second + 1
            self.assertEqual(say(b, '', watch).get('ticket'), watch)
        b.rows.append(dict(title='Orchid', sid='new', status='busy'))
        b.job = lambda *args: dict(machine='desk', sid='new', state='done')
        self.assertEqual(say(b, '', watch)['focus']['sid'], 'new')
        say(b, 'yes', ticket, auto=True)
        self.assertEqual(len(calls), 1)
