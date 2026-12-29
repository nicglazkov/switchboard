"""Spoken board exchanges with only the computer and chat operations faked."""
import ast
from pathlib import Path
import re
import unittest
from tests.test_voice import SPOKEN
from tests.test_voice_words import setup

CASES = """offer|run|sure;Uh, sure;yeah go for it;please do;Go right ahead;yeah, sounds good;yes please;of course;go for it, thanks;Absolutely;okay then;make it so;yes?;sure?;Sure, I guess;I think so;Yes, I think so;Yeah, make it so please;I guess so;yes, start it;let’s do that;mm-hm;you bet;by all means;yes indeed;alright;uh huh
offer|codex|yeah and use Codex for it;yes with Codex;sure use Codex;okay and use Codex please;yes, using Codex
offer|cancel|never mind;nope;No thanks;actually, never mind;I changed my mind;forget it;skip it;not yet;no no no;cancel that;no, don’t;not right now;nah;stop
offer|keep|yes, and what time will it finish?;Yes, and check why?;yes, but wait;yes, if the tests pass;Maybe;I’m not sure;which one is faster?;what will that cost?;how much longer;why this computer;will it change my files;is that safe;can I undo it;what was the question;what did you say?;repeat that;say that slower;slower please;read it again;wait a minute;hold on a second;give me a sec;hang on;hmm;let me think;just a second;yes, and check if it works;yes, and test it unless it’s late;yes but after lunch;yeah, maybe tomorrow;yes, and how much will it cost;yes, and what time will it finish;could you say that again;are you sure;yes, on the laptop?;yes, and tell me why?;yes, and check that first;yes, and test that if possible;yes, and tell Launch to wait;yes, and use Codex if possible;uh, I’m thinking;no wait;what if it fails;yes, but;would that be quicker;yes and;[silence]
offer|agent|actually use Codex;no, use Codex instead;with Codex please;use Codex for it;and use Codex instead
offer|added|also check the logs;include a short note;and run lint too;look at the second file;I mean the mobile build
offer|status|who needs me;anything running;which computers are online;what finished
unheard|keep|mm-hm;sure;yeah;yes please;okay;go ahead;uh huh;go for it
board|running|what’s running?;who is working;is anything running;What are we working on;hey, what’s going on;what’s still running;which chats are busy;anyone working;what’s in progress;what is running now
board|needs|who needs me;any questions;anything waiting on me;does anything need me;what needs an answer;what’s waiting;who’s waiting on me;anyone need me;anything need my attention;who is waiting for me
board|online|which computers are online;what computers are online;which computers are up;what computers are available;which machines are online
board|done|what just finished;did anything finish;what’s done;which chats are finished;anything done
board|new|help me write replies to the landlord;find a good board game for four;I need a computer vision script;is the server running out of disk space;fix the build, no, the test runner;quiero revisar los tests;check la carpeta de fotos;can you make the label say Bonjour;I want to translate this into Spanish;remind me how to make tea;I need help planning a walk;start a chat to check the build;start a Codex chat on Laptop to test this;[story]
board|tap|allow once;allow it;approve it;deny it;approve once;allow it once;approve;grant permission;allow always;yes allow it
board|split|tell Launch to run tests and tell Max to wait;open Launch and then tell Max to stop;start a chat to fix it and then tell Launch to wait;start a chat to test this and open Max;stop Launch and open Max
board|repeat|say that slower;what did you say?;repeat that;say it again;read it again;slower please
board|back|go back;back to the board;end voice;stop talking
board|hold|hold on;hold on a second;give me a second;wait a minute;hang on;just a sec
board|named|open Launch;talk to Launch;go to chat Launch
board|stop|stop Launch;ask Launch to stop working
board|wake|tell Garden to finish;ask Garden to check again
board|busy|tell Launch to run lint;ask Launch to retry
board|waiting|tell Colors to run lint;ask Colors to retry
choose|named|one;the first one;number one;1;the first;option 1;Launch
choose|second|two;the second one;number two;2;the second;option two;Colors
machine|laptop|Laptop;the second one;option two;2;number 2;the laptop please
machine|desk|desk;the first one;one;option 1;number one
one|desk|yes;that one;the only one;use that one
none|offline|start a chat to test it;start a chat on Laptop to test it;help me plan dinner
off|offline|start a chat on Laptop to test it;check the new label
remember|named|that one;the first one;open that one
board|find|the thing from yesterday;the chat from yesterday;find the chat about yesterday
board|guess|open Lanch;open Launche
offer|keep|sí, pero espera;yes, maybe;yeah, but is it safe;yes, if you can;yes, on second thought;yes, and check the price tomorrow;yes and show the results unless they are private
offer|cancel|no gracias;no, gracias;forget about it
offer|agent|actually, no, use Codex;change that to Codex
board|quiet|mm-hm;um;well;[silence]"""


def play(scene, words):
    board = setup()
    if scene in ('one', 'none', 'off'):
        machines = board.fleet.snapshot()['machines']
        for m in machines:
            m['online'] = scene == 'one' and m['name'] == 'desk'
        board.fleet.snapshot = lambda: dict(machines=[] if scene == 'none' else machines)
        board.feat.auto.route = lambda *a, **kw: {}
    first = dict(offer='Start a chat on Laptop to run lint', unheard='Start a chat on Laptop to run lint',
                 choose='Open', machine='Start a chat on sofa to run lint',
                 one='Start a chat on Laptop to run lint', remember="What’s running?")
    previous = board.board(first[scene]) if scene in first else {}
    if words == '[story]':
        words = 'We spent a while talking about the new kitchen. ' * 155 + 'Please draw a plan.'
    result = board.board('' if words == '[silence]' else words, previous.get('ticket'), heard=scene != 'unheard')
    action = next((x[2] for k, x in board.voice.tickets.items() if k == result.get('ticket')), {})
    return board, result, action


def rows():
    for line in CASES.splitlines():
        scene, expected, samples = line.split('|')
        for words in samples.split(';'):
            yield scene, expected, words



EXPECTED = {
    "run": "On it.",
    "codex": "On it.",
    "cancel": "Cancelled.",
    "keep": "",
    "agent": "with Codex",
    "added": "Added that.",
    "status": "Start a new chat",
    "running": "Working, Launch",
    "needs": "Needs you, Colors",
    "online": "Online, desk, Laptop",
    "done": "Finished, Garden",
    "new": "Start a new chat",
    "tap": "Tap to answer",
    "split": "one at a time",
    "repeat": "reply to repeat",
    "back": "Back on the board",
    "hold": "Okay.",
    "named": "Talk to Launch",
    "stop": "Stop work in Launch",
    "wake": "Wake and send in Garden",
    "busy": "Send this message in Launch",
    "waiting": "Answer the open question",
    "second": "Talk to Colors",
    "laptop": "on Laptop?",
    "desk": "on desk?",
    "offline": "can’t reach a computer",
    "find": "Which chat",
    "guess": "Launch on desk?",
    "quiet": "What would you like"
}


class SpokenWalk(unittest.TestCase):
    def test_walk(self):
        for scene, expected, words in rows():
            with self.subTest(scene=scene, words=words):
                board, result, action = play(scene, words)
                line = result['say']
                self.assertIn(EXPECTED[expected], line)
                self.assertLessEqual(line.count('?'), 1)
                self.assertLessEqual(len(re.split(r'(?<=[.?!])\s+', line)), 2)
                self.assertLessEqual(len(line.split()), 40)
                if expected in ('run', 'codex'):
                    self.assertEqual(len(board.sent), 1)
                    sent = board.sent[0]
                    self.assertEqual(sent['machine'], 'laptop')
                    self.assertEqual(sent.get('agent'), 'codex' if expected == 'codex' else None)
                    self.assertEqual(sent['prompt'].removesuffix(SPOKEN), 'run lint')
                    continue
                self.assertFalse(board.sent)
                if expected in ('keep', 'agent', 'status', 'added', 'desk', 'laptop', 'new',
                                'named', 'second', 'busy', 'wake', 'stop'):
                    self.assertTrue(result.get('ticket'))
                    self.assertEqual([x['say'] for x in result['choices']], ['yes', 'no'])
                if expected in ('keep', 'agent', 'status', 'desk', 'laptop', 'added'):
                    self.assertEqual(action['text'], 'run lint' + ('\n' + words if expected == 'added' else ''))
                    self.assertEqual(action['new']['machine'], 'desk' if expected == 'desk' else 'laptop')
                    if expected == 'keep':
                        self.assertTrue('on Laptop?' in line or line == 'Take your time.')
                    if expected == 'status':
                        self.assertRegex(line, r'^(Working|Online|Finished|Needs you)')
                if expected == 'new':
                    task = words.split(' to ', 1)[-1] if words.startswith('start a ') else words
                    if words == '[story]':
                        task = 'We spent a while talking about the new kitchen. ' * 155 + 'Please draw a plan.'
                    self.assertEqual(action['text'], task)
                if expected in ('cancel', 'quiet', 'offline', 'tap', 'split', 'waiting', 'repeat'):
                    self.assertNotIn('ticket', result)
                if expected in ('offline', 'split', 'waiting'):
                    self.assertTrue(result['keep'])
                if expected == 'find':
                    self.assertIn('new chat', [x['say'] for x in result['choices']])

    def test_dictation_in_every_scene(self):
        for scene, expected, words in rows():
            if words == '[silence]':
                continue
            if words == '[story]':
                words = 'An earlier thought. ' * 300 + 'Please make a plan.'
            spoken = 'Um, ' + words.upper().rstrip('?.!') + '?'
            with self.subTest(scene=scene, words=spoken[:100]):
                board, result, action = play(scene, spoken)
                self.assertTrue(result['say'].strip())
                self.assertEqual(len(board.sent), int(expected == 'run'))
                if expected == 'run':
                    self.assertEqual(board.sent[0]['prompt'].removesuffix(SPOKEN), 'run lint')
                elif expected in ('codex', 'agent', 'keep', 'added'):
                    self.assertEqual(action['text'], 'run lint')
                elif expected not in ('new', 'quiet'):
                    self.assertIn(EXPECTED[expected], result['say'])
                elif expected == 'new':
                    self.assertTrue(result.get('ticket'))

    def test_questions_and_conditions_leave_the_original_intact(self):
        for words in ('Yes and how much longer', 'Yes and what happens next', 'Sure and check provided it is free',
                      'Yes and run it assuming we have time', 'Um, absolutely if it is free',
                      'Yes and run lint as long as it is free', 'Yes and tell me how long will that take',
                      'Yes and show the result or maybe wait', 'Yes, on the laptop?', 'Yes? No?',
                      'Go ahead and check if it works', 'Of course, only after lunch',
                      'Yes and run it in ten minutes', 'Yes and run it in twenty five minutes', 'Yeah and start as soon as it is free'):
            with self.subTest(words=words):
                board, result, action = play('offer', words)
                self.assertFalse(board.sent)
                self.assertEqual(action['text'], 'run lint')
                board.board('Absolutely sure?', result['ticket'])
                self.assertEqual([m['prompt'].removesuffix(SPOKEN) for m in board.sent], ['run lint'])

    def test_two_new_chats_leave_both_requests_for_review(self):
        for words in ('Start a chat to write tests and start another chat to review them',
                      'Start a chat to run lint, then create a new Codex chat to fix the errors',
                      'Tell Launch to check and open the file and then ask Max to retry'):
            board, result, _ = play('board', words)
            self.assertFalse(board.sent)
            self.assertTrue(result['keep'])
            self.assertNotIn('ticket', result)
            self.assertIn('one at a time', result['say'])

    def test_control_phrases_match_the_clients(self):
        root = Path(__file__).resolve().parents[1]
        if not (root / 'ios').is_dir():
            self.skipTest('the iPhone app is not in the public copy')

        def read(path):
            return (root / path).read_text(encoding='utf-8')

        tree = ast.parse(read('server/voice.py'))
        swift = read('ios/Shared/Core/TalkAudio.swift')
        rust = read('native/crates/sb-desktop/src/voice/mod.rs')

        def phrases(text, start, end):
            return set(re.findall(r'"([^"]+)"', text.split(start, 1)[1].split(end, 1)[0]))

        aside = next(node.value.args[0].value for node in tree.body
                     if isinstance(node, ast.Assign) and getattr(node.targets[0], 'id', None) == 'ASIDE')
        self.assertIn(aside, swift)
        self.assertIn(aside, rust)
        android = read('android-native/core/src/main/kotlin/dev/switchboard/core/Voice.kt')
        self.assertIn(aside, android)
        keys = {'repeat the question': 'repeat', 'forget about it': 'dismiss', 'approve once': 'permission'}
        groups = {}
        for node in ast.walk(tree):
            if isinstance(node, ast.Compare) and isinstance(node.left, ast.Name) and node.left.id in ('word', 'command_word'):
                values = node.comparators[0]
                if isinstance(values, ast.Tuple) and all(isinstance(x, ast.Constant) for x in values.elts):
                    for marker in ('repeat the question', 'forget about it', 'approve once', 'wait a minute'):
                        group = set(ast.literal_eval(values))
                        if marker in group:
                            groups[marker] = group
        local = rust.split('fn local_board_reply', 1)[1].split('#[test]', 1)[0]
        phone = swift.split('static func localReply', 1)[1]
        for marker, ios, desktop in (
            ('repeat the question', phrases(swift, 'static func repeats', '].contains'),
             phrases(local, 'fn repeats_reply', '\n}')),
            ('forget about it', phrases(phone, 'if [', '].contains'),
             phrases(local, 'Some("Tap to answer in the chat.")', '=>')),
            ('approve once', phrases(phone.split('return "Nothing new sent."', 1)[1], 'if [', '].contains'),
             phrases(local, 'match board_request_phrase', '=>'))):
            self.assertEqual(groups[marker], ios, marker)
            self.assertEqual(groups[marker], desktop, marker)
            self.assertEqual(groups[marker], phrases(android, 'val ' + keys[marker] + ' = setOf(', '\n    )'), marker)
        mobile = read('ios/Shared/Core/TalkMind.swift').split('static func holdsFloor', 1)[1]
        holds = phrases(mobile, 'return [', '].contains')
        desktop = read('native/crates/sb-desktop/src/voice/mind.rs').split('pub fn holds_floor', 1)[1]
        self.assertEqual(holds, phrases(android, 'val hold = setOf(', '\n    )'))
        self.assertEqual(holds, phrases(desktop, 'matches!(', '\n}'))
        self.assertEqual({x.replace(',', '') for x in groups['wait a minute']}, holds)

    def test_heard_choices(self):
        for words, index in [('the first one', 0), ('Light', 0), ('Dark please', 1), ('Um, DARK?', 1), ('option 2 please', 1),
                             ('number two', 1), ('the second one', 1), ('one or two', None), ('Light?', 0),
                             ('mm-hm', None), ('two if it works', None)]:
            with self.subTest(words=words):
                b = setup()
                b.q.update(kind='question', title='Claude has a question', line='Which theme?', choices=['answer'],
                           detail=[], questions=[dict(question='Which theme?', options=[dict(label='Light'), dict(label='Dark')])])

                def turn(text, ticket=None):
                    return b.say(text, op='board', tap_only=False, heard=True, ticket=ticket)

                q = turn('What is Colors asking?')
                a = turn(words, q['ticket'])
                self.assertFalse(b.sent)
                if index is None:
                    self.assertEqual(a['say'], q['say'])
                else:
                    self.assertIn('Choose ' + ['Light', 'Dark'][index], a['say'])
                    turn('yes', a['ticket'])
                    self.assertEqual([x['answers'] for x in b.sent], [[dict(pick=[index])]])

    def test_permission_and_misheard_names(self):
        b = setup()
        for tap in (True, False):
            q = b.say('What is Colors asking?', op='board', tap_only=tap)
            self.assertIn('Tap', q['say'])
            self.assertNotIn('ticket', q)
        guess = b.board('Open Lanch')
        self.assertIn('Talk to Launch', b.board('yes', guess['ticket'])['say'])
        self.assertFalse(b.sent)

    def test_question_as_work(self):
        b = setup()
        q = b.board('New chat')
        task = 'Can you fix the lamp?'
        offer = b.board(task, q['ticket'])
        self.assertFalse(b.sent)
        b.board('sure', offer['ticket'])
        self.assertEqual(b.sent[0]['prompt'].removesuffix(SPOKEN), task)
