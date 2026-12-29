"""Real tickets on the board. Each cell is a person speaking and a fragment of the answer."""
import unittest

from tests.test_voice import SPOKEN
from tests.test_voice_words import setup
from voice import spoken_pick


# A tilde means the person spoke over the question. A blank is silence.
BOARD = """Start a chat on Laptop to run lint>Start|What was that?>Laptop|How much will it cost?>estimate|Sure>On it
Tell Launch to retry>Send|I missed that>Send|What did I ask?>retry|Yeah>On it
New chat>work on|On Laptop>work on|Compare both menus>Laptop|What did I ask for?>Compare|Okay>On it
Start a chat on Laptop to test search>Laptop|Wait>Take|Ha ha>Laptop|Maybe tomorrow>Laptop|Cancel>Cancelled
Start a chat on Laptop to review colors>Laptop|>Laptop|~sure>Laptop|Repeat please>Laptop|Yes>On it
Open Launch>Talk|Come again?>Launch|Sorry, what was that?>Launch|Never mind>Cancelled
What’s running?>Launch|What was that?>Launch|Who needs me?>Colors|One more time>Colors
Read the reply in Launch>passed|What was that again?>passed|Say it slower>passed|Go back>board
What did Launch say?>passed|I missed the last part>passed|A little slower>passed|Who needs me?>Colors
Open Lanch>Launch|What was that?>Launch|Yes>Talk|No thanks>Cancelled
Start a chat on sofa to test search>computer|First, no, the second>Laptop|Which computer?>Laptop|Sure>On it
Start a chat on sofa to fix scrolling>computer|Two, I mean one>desk|Read it back>fix scrolling|Yes>On it
Start a chat on sofa to run lint>computer|Ha ha>computer|The second one>Laptop|Nope>Cancelled
Tell Launch to retry>Send|~and run lint>Added|What was that?>Send|Go for it>On it
Ask Launch to try red>Send|~with blue buttons>Added|Who needs me?>Colors|Yeah>On it
Start a chat on Laptop to check the build>Laptop|Yes but wait>Laptop|How long will that take?>know|Not yet>Cancelled
Start a chat on Laptop to run tests>Laptop|Yes, if it is free>Laptop|Will that cost extra?>estimate|Forget it>Cancelled
Start a chat on Laptop to check labels>Laptop|Use Codex>Codex|What did I ask?>check labels|Sure>On it
Start a chat on Laptop to run lint>Laptop|I meant OpenCode>OpenCode|Are you sure?>OpenCode|Cancel>Cancelled
Start a chat on Laptop to test fonts>Laptop|Make that Antigravity>Antigravity|What was that?>Antigravity|No>Cancelled
Start a chat on Laptop to run tests>Laptop|With GitHub Copilot>Copilot|What finished?>Garden|Sure>On it
Start a Codex chat on Laptop to compare files>Codex|Use Claude Code>Claude Code|Is that safe?>guarantee|No thanks>Cancelled
Tell Launch to retry>Send|Approve that>Tap|What did I ask?>retry|Cancel>Cancelled
Start a chat on Laptop to read the log>Laptop|Allow once>Tap|Who needs me?>Colors|Yes>On it
Open Launch>Talk|Deny that>Tap|Repeat that please>Talk|No>Cancelled
Who needs me?>Colors|What is Colors asking?>Tap|Grant access>Tap|What’s running?>Launch
Tell Launch to retry>Send|Yes allow once>Tap|Hold on>Take|No thanks>Cancelled
Tell Launch to retry>Send|Yes>On it|Allow that>Tap|What’s running?>Launch|Stop>running
What’s running?>Garden|Second one>Garden|No, the other one>Launch|Yes>Talking|Go back>board
What’s running?>Garden|First one>Launch|Actually the other one>Garden|What was that?>Garden|Cancel>Cancelled
Open>Which|The first one>Launch|Wait, no, the second one>Colors|Cancel>Cancelled
Open Launch>Talk|Actually, open Max>Max|Say that again please>Max|Yes>Talking|Go back>board
Stop Launch>Stop work|Yes but wait>Stop work|~yes>Stop work|No>Cancelled
Tell Garden to finish>Wake|What are you going to send?>finish|Will it change my files?>guarantee|Cancel>Cancelled
Tell Launch to run tests and tell Max to wait>one at a time|Tell Launch to run tests>Send|Who needs me?>Colors|Yes>On it
New chat>work on|[story]>Start|What did I ask?>full wording|What’s running?>Launch|Sure>On it
Start a chat on Laptop to [story]>Start|Hold on>Take|I missed that>Start|Yes>On it
Start a chat on Laptop to check the password>Laptop|Read it back>full wording|Wait a minute>Take|Cancel>Cancelled
Tell Launch to retry>Send|~yes>Send|Ha ha>Send|Yes and how long will it take?>know|Sure>On it
Hello>help|Who needs me?>Colors|Open that one>Colors|What was that?>Colors|Never mind>Cancelled"""

# Row number, destination and exact original payload. Every other row must leave the agent alone.
DELIVERIES = {
    1: ('laptop', 'run lint'), 2: ('a', 'retry'), 3: ('laptop', 'Compare both menus'),
    5: ('laptop', 'review colors'), 11: ('laptop', 'test search'), 12: ('desk', 'fix scrolling'),
    14: ('a', 'retry\nand run lint'), 15: ('a', 'try red\nwith blue buttons'),
    18: ('laptop', 'check labels'), 21: ('laptop', 'run tests'), 24: ('laptop', 'read the log'),
    28: ('a', 'retry'), 35: ('a', 'run tests'), 36: ('desk', '[story]'), 37: ('laptop', '[story]'),
    39: ('a', 'retry'),
}
STORY = ('The first thing is the layout. I thought it was the spacing, but maybe the font changed. '
         'Wait, I mean the title font, not the body. Then there is the way it scrolls. ') * 24 + 'Compare both versions.'


class VoiceConversation(unittest.TestCase):
    def test_board_walks(self):
        self.assertEqual(len(BOARD.splitlines()), 40)
        for i, row in enumerate(BOARD.splitlines(), 1):
            board = setup()
            if i in (29, 30):
                board.rows[-1].update(status='busy')
            if i == 33:
                board.rows[0]['turn_started'] = 100
            ticket = None
            with self.subTest(conversation=i):
                for n, cell in enumerate(row.split('|'), 1):
                    words, expected = cell.split('>')
                    said = words.lstrip('~').replace('[story]', STORY)
                    answer = board.board(said, ticket, heard=not words.startswith('~'))
                    ticket = answer.get('ticket')
                    self.assertIn(expected, answer['say'], (n, words, answer))
                    self.assertLessEqual(len(answer['say'].split()), 40)
                    if expected != 'On it' and i != 28:
                        self.assertFalse(board.sent)
                actual = [(m.get('sid') or m.get('machine'), m.get('text', m.get('prompt', '')).removesuffix(SPOKEN))
                          for m in board.sent]
                if i in DELIVERIES:
                    dest, text = DELIVERIES[i]
                    self.assertEqual(actual, [(dest, text.replace('[story]', STORY))])
                else:
                    self.assertFalse(actual)

    def test_replay_uses_the_spoken_line_only_in_the_same_chat(self):
        board = setup()
        first = board.board('Read the last reply in Launch')
        self.assertIn('passed', first['say'])
        board.get = lambda path: self.fail('Replay fetched a different answer')
        self.assertEqual(board.board('What was that?')['say'], first['say'])
        board.rows[0]['sid'] = 'changed'
        self.assertNotIn('passed', board.board('What was that?')['say'])
        self.assertFalse(board.sent)

    def test_replayed_request_requires_a_finished_prompt_and_runs_once(self):
        for phrase in ('What was the question?', 'Say that slower', 'I missed that'):
            board = setup()
            original = board.board('Start a chat on Laptop to run lint')
            replay = board.board(phrase, original['ticket'])
            self.assertEqual(replay['choices'], original['choices'])
            again = board.board('sure', replay['ticket'], heard=False)
            self.assertFalse(board.sent)
            self.assertIn('Laptop', again['say'])
            self.assertIn('On it', board.board('sure', again['ticket'])['say'])
            for answer in (original, replay, again):
                board.board('sure', answer['ticket'])
            self.assertEqual([m['prompt'].removesuffix(SPOKEN) for m in board.sent], ['run lint'])

    def test_side_questions_leave_every_choice_and_the_ticket_intact(self):
        for text, choice in [('Tell Launch to retry', None), ('Tell Missing to retry', 'Launch'),
                             ('Start a chat on sofa to retry', 'Laptop'), ('New chat', 'retry')]:
            board = setup()
            offer = board.board(text)
            for words in ('How long will this take?', 'Yes, and what will that cost?', 'Read it back'):
                side = board.board(words, offer['ticket'])
                self.assertEqual(side['ticket'], offer['ticket'])
                self.assertEqual(side['choices'], offer['choices'])
                self.assertFalse(board.sent)
            if choice:
                offer = board.board(choice, offer['ticket'])
            board.board('sure', offer['ticket'])
            self.assertEqual([m.get('text', m.get('prompt', '')).removesuffix(SPOKEN) for m in board.sent], ['retry'])

    def test_pick_does_not_shorten_names_or_turn_work_into_a_choice(self):
        for name in ('The first', 'The second one', 'The draft, no, second', 'Actually, first', 'No way'):
            choices = [dict(say='Red'), dict(say='Blue'), dict(say=name)]
            self.assertEqual(spoken_pick(name, choices), name)
            self.assertEqual(spoken_pick('first, no, Blue', choices), 'Blue')
            for words in ('Write no second', 'The budget is actually Blue', 'Find a game, no, Blue'):
                self.assertEqual(spoken_pick(words, choices), words)

    def test_short_title_beats_a_correction(self):
        for title in ('No way', 'Actually, second', 'Draft, no, second', 'Actually, open Max'):
            board = setup()
            board.rows[0]['title'] = title
            offer = board.board('Open')
            selected = board.board(title, offer['ticket'])
            self.assertIn('Talk to ' + title, selected['say'])
            self.assertFalse(board.sent)

    def test_complete_sentences_are_neither_laughter_nor_controls(self):
        for words in ('Ha Long Bay itinerary', 'Find out what was the question about',
                      'Say that again in Spanish', 'Help me work out how long it will take'):
            board = setup()
            proposal = board.board(words)
            self.assertEqual(board.voice.tickets[proposal['ticket']][2]['text'], words)
            self.assertFalse(board.sent)
