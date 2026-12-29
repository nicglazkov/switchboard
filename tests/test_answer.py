"""Answering a prompt without its terminal (#159): a fake Claude Code asks through the hook, a fake server answers."""
import json, os, stat, subprocess, sys, threading, time, unittest
from pathlib import Path
from unittest import mock
if not all((Path(__file__).resolve().parents[1] / f).is_file() for f in ['agent/sb.py']):
    raise unittest.SkipTest('Required sources are missing')

from tests.helpers import ROOT, shut_dir, until, user, assistant, write_transcript
from tests.test_jobs import JobBase
from tests.test_rpc import RpcBase, NOW, SID_A, SID_B

BY = {'app': 'iPhone', 'device': 'Phone', 'from': '192.0.2.7'}
QUESTIONS = {'questions': [
    {'question': 'Which color?', 'header': 'Color', 'multiSelect': False,
     'options': [{'label': 'Red', 'description': 'warm'}, {'label': 'Blue', 'description': 'cool'}]},
    {'question': 'Which rooms?', 'header': 'Rooms', 'multiSelect': True,
     'options': [{'label': 'Hall', 'description': ''}, {'label': 'Attic', 'description': ''}]}]}


class AnswerBase(RpcBase):
    def setUp(self):
        super().setUp()
        (self.sb.SB_HOME / 'answer.on').parent.mkdir(parents=True, exist_ok=True)
        (self.sb.SB_HOME / 'answer.on').touch()
        self.sb.GATE_TICK, self.sb.GATE_TAKE, self.sb.GATE_SURE = 0.01, 2.0, 2.0
        self.sb.claude_version = lambda: '2.1.358'
        self.sb.process_table = dict
        self.sb.claude_agents = lambda: self.sb.norm_agents(self.agents())
        self.kind, self.status, self.pings = 'background', 'waiting', []
        env = mock.patch.dict(os.environ, {'CLAUDE_JOB_DIR': str(self.tmp / 'job')})
        env.start()
        self.addCleanup(env.stop)
        self.threads = []
        self.addCleanup(self.let_go)

    def test_result_survives_a_large_compaction(self):
        path = self.tmp / 'large.jsonl'
        rows = [{'message': {'content': [{'type': 'tool_use', 'name': 'Bash', 'id': 'a', 'input': {}}]}},
                {'type': 'system', 'subtype': 'compact_boundary', 'text': 'a' * 2100000},
                {'message': {'content': [{'type': 'tool_result', 'tool_use_id': 'a'}]}}]
        path.write_text(''.join(json.dumps(r) + '\n' for r in rows), encoding='utf-8')
        self.assertEqual(self.sb._gate_results(path, self.sb.gate_digest('Bash', {})), {'a'})

    def let_go(self):
        for r in self.sb.gate_opens(time.time()):
            self.sb.gate_close(r, 'test over')
        for t in self.threads:
            t.join(5)

    def agents(self):
        """What the fake Claude Code says runs: a chat goes on once its last prompt was answered."""
        status, asks = self.status, self.sb._gate_glob
        took = sorted(asks('*.taken.json'), key=lambda f: f.stat().st_mtime_ns)
        if status == 'waiting' and took and not asks('*.open'):
            status = 'idle' if self.sb._jdict(took[-1]).get('choice') == 'interrupt' else 'busy'
        return [{'sessionId': SID_A, 'id': 'aaaaaaaa', 'kind': self.kind, 'status': status, 'pid': 5}]

    def inp(self, tool='Bash', ti=None, **kw):
        return dict({'hook_event_name': 'PermissionRequest', 'session_id': SID_A, 'cwd': '/p', 'permission_mode': 'default',
                     'transcript_path': '', 'tool_name': tool, 'tool_input': {'command': 'rm -r build'} if ti is None else ti}, **kw)

    def ask(self, *a, **kw):
        """Claude Code asks: the hook runs as it would, in a thread. Returns its box ({'out'} once it ended) and id."""
        box, inp = {}, self.inp(*a, **kw)
        had = {r['id'] for r in self.sb.gate_opens(time.time())}

        def run():
            box['out'] = self.sb.gate_hook(inp, agents=self.agents, ping=lambda: self.pings.append(1))
        t = box['t'] = threading.Thread(target=run, daemon=True)
        self.threads.append(t)
        t.start()
        for _ in range(500):
            new = [r['id'] for r in self.sb.gate_opens(time.time()) if r['id'] not in had]
            if new or not t.is_alive():
                return box, new[0] if new else None
            time.sleep(0.01)
        self.fail('the hook did nothing')

    def decision(self, box):
        box['t'].join(5)
        self.assertFalse(box['t'].is_alive(), 'the hook still waits')
        return box['out'] and box['out']['hookSpecificOutput']['decision']

    def rpc(self, verb, **kw):
        return self.sb.rpc(dict({'verb': verb, 'sid': SID_A}, **kw), time.time())

    def answer(self, qid, choice, **kw):
        return self.rpc('answer', id=qid, choice=choice, by=BY, **kw)


class AnswerTest(AnswerBase):
    def test_a_request_says_exactly_what_it_would_run(self):
        self.transcript(SID_A, str(self.root / 'proj'), time.time())
        cmd = 'echo one\nrm -rf /tmp/x   # ' + 'y' * 3000
        _, qid = self.ask(ti={'command': cmd, 'timeout': 5})
        self.assertRegex(qid, r'^q-[0-9a-f]{32}$')
        until(lambda: self.pings, 'the server is told')  # just after the request is there to see
        self.assertEqual(self.pings, [1])
        r = self.rpc('asks')
        a = r['asks'][0]
        self.assertEqual((r['can'], a['id'], a['kind'], a['choices'], a['title']), (True, qid, 'permission', ['allow', 'deny'], 'Run a command'))
        self.assertEqual(a['detail'], [{'name': 'command', 'value': cmd}, {'name': 'timeout', 'value': '5'}])
        self.assertAlmostEqual(a['asked'], time.time(), delta=5)
        self.assertNotIn('digest', a)
        row = next(s for s in self.sb.rpc({'verb': 'list'}, time.time(), agents=self.agents())['sessions'] if s['sid'] == SID_A)
        self.assertEqual([x['id'] for x in row['asks']], [qid])
        self.assertLessEqual(len(row['asks'][0]['line']), 160)
        if os.name != 'nt':
            for f in self.sb._gate_dir().iterdir():
                self.assertEqual(stat.S_IMODE(f.stat().st_mode), 0o600)

    def test_yes_and_no(self):
        box, qid = self.ask()
        r = self.answer(qid, 'allow')
        self.assertTrue(r['ok'], r)
        self.assertEqual(self.decision(box), {'behavior': 'allow'})
        box, qid = self.ask()
        self.assertTrue(self.answer(qid, 'deny', message='Use the other folder.')['ok'])
        self.assertEqual(self.decision(box), {'behavior': 'deny', 'message': 'Use the other folder.'})

    def test_past_opens_only_the_newest_question_bodies(self):
        sb = self.sb
        for i in range(60):
            qid = f'q-{i:032x}'
            sb._jput(sb._gate_file(qid, '.taken'), dict(id=qid, sid=SID_A, at=i))
            sb._jput(sb._gate_file(qid), dict(title=str(i)))
        with mock.patch.object(sb, '_gate_file', wraps=sb._gate_file) as body:
            rows = sb.gate_past(SID_A)
            self.assertEqual(body.call_count, sb.GATE_PAST)
            self.assertEqual([r['title'] for r in rows], [str(59-i) for i in range(sb.GATE_PAST)])

    def test_typed_message_cannot_grant_permission(self):
        box, qid = self.ask()
        self.assertFalse(self.answer(qid, 'allow', typed=True)['ok'])
        self.assertTrue(self.answer(qid, 'answer', typed=True, answers=[])['before_send'])
        self.assertTrue(self.answer(qid, 'deny', typed=True, message='yes')['ok'])
        self.decision(box)
        self.assertEqual(self.rpc('asks')['past'][0]['choice'], 'deny')

    def test_an_answer_goes_in_once_and_is_kept_with_who_gave_it(self):
        box, qid = self.ask()
        self.assertNotIn('already', self.answer(qid, 'allow'))
        self.decision(box)
        again = self.answer(qid, 'allow')
        self.assertEqual((again['ok'], again['already'], again['by']), (True, True, BY))
        other = self.answer(qid, 'deny')
        self.assertFalse(other['ok'])
        self.assertIn('already answered from Phone', other['error'])
        past = self.rpc('asks')['past']
        self.assertEqual([(p['id'], p['choice'], p['by'], p['detail'][0]['value']) for p in past], [(qid, 'allow', BY, 'rm -r build')])

    def test_an_old_decision_cannot_answer_an_identical_new_prompt(self):
        box, first = self.ask()
        self.assertTrue(self.answer(first, 'allow')['ok'])
        self.decision(box)
        self.status = 'waiting'
        box, second = self.ask()
        self.assertNotEqual(first, second)
        self.assertFalse(self.answer(first, 'deny')['ok'])
        self.assertEqual([q['id'] for q in self.rpc('asks')['asks']], [second])
        self.assertTrue(self.answer(second, 'deny')['ok'])
        self.assertEqual(self.decision(box)['behavior'], 'deny')

    def test_codex_decisions_stay_in_the_terminal(self):
        with self.assertRaisesRegex(self.sb.RpcError, 'Codex terminal'):
            self.sb.gate_answer({'agent': 'codex'}, {}, time.time(), self.agents)

    def test_two_devices_at_once_have_one_winner(self):
        for _ in range(15):
            box, qid = self.ask()
            got = {}
            ts = [threading.Thread(target=lambda c=c: got.update({c: self.answer(qid, c)})) for c in ('allow', 'deny')]
            [t.start() for t in ts]
            [t.join(10) for t in ts]
            won = [c for c in got if got[c]['ok']]
            self.assertEqual(len(won), 1, got)
            self.assertEqual(self.decision(box)['behavior'], won[0])

    def test_an_answer_that_comes_just_after_another_hears_of_that_one(self):
        for step in ('gate_opens', 'gate_waiting'):  # the first one goes in while the second is being checked
            for second in ('deny', 'allow'):
                with self.subTest((step, second)):
                    self.status = 'waiting'
                    box, qid = self.ask()
                    real, first = getattr(self.sb, step), []

                    def late(*a):
                        if not first:
                            first.append(1)
                            first.append(self.answer(qid, 'allow'))
                            self.decision(box)
                            self.status = 'busy'
                            a = (a[0], self.sb.claude_agents()) if step == 'gate_waiting' else a  # as Claude Code says it by now
                        return real(*a)
                    with mock.patch.object(self.sb, step, late):
                        r = self.answer(qid, second)
                    self.assertTrue(first[1]['ok'], first)
                    if second == 'allow':
                        self.assertEqual((r['ok'], r.get('already'), r.get('by')), (True, True, BY), r)
                    else:
                        self.assertIn('already answered from Phone', r['error'])

    def busy(self, end, times):
        """Windows, where a file that ends so can't be read the first `times` times: another program renames it right now."""
        real, left = Path.read_text, [times]

        def read(p, *a, **kw):
            if p.name.endswith(end) and left[0]:
                left[0] -= 1
                raise PermissionError(13, 'Permission denied')
            return real(p, *a, **kw)
        for m in (mock.patch.object(self.sb, 'IS_WIN', True), mock.patch.object(self.sb, '_pid_alive_win', lambda pid: True),
                  mock.patch.object(Path, 'read_text', read)):
            m.start()
            self.addCleanup(m.stop)
        return left

    def test_the_second_device_always_gets_a_clear_reply(self):
        box, qid = self.ask()
        self.assertTrue(self.answer(qid, 'allow')['ok'])
        self.decision(box)
        left = self.busy('.taken.json', 3)
        self.assertIn('already answered from Phone', self.answer(qid, 'deny')['error'])
        left[0] = 10 ** 9  # and when it stays that way
        r = self.answer(qid, 'deny')
        self.assertFalse(r['ok'])
        self.assertIn("can't read what the answer was", r['error'])

    def test_a_prompt_that_cannot_be_read_right_now_stays_open(self):
        box, qid = self.ask()
        left = self.busy(f'{qid}.json', 10 ** 9)
        mark = self.sb._gate_dir() / f'{SID_A}.{qid}.open'
        busy = []
        self.assertEqual((self.sb.gate_opens(time.time(), None, busy), busy, mark.exists()), ([], [qid], True))
        for r in (self.answer(qid, 'allow'), self.rpc('asks', sid=SID_A)):
            self.assertFalse(r['ok'])
            self.assertIn("can't read this prompt right now", r['error'])
        self.assertEqual(self.rpc('interrupt')['how'], 'stop', 'stopping needs nothing from that file')
        real = self.sb._gate_read  # and when it is only the second look, after the request itself was read
        left[0], n = 0, []

        def second(p):
            n.append(p.name)
            if n.count(f'{qid}.json') == 2:
                raise PermissionError(13, 'Permission denied')
            return real(p)
        with mock.patch.object(self.sb, '_gate_read', second):
            self.assertIn("can't read this prompt right now", self.answer(qid, 'allow')['error'])
        self.assertTrue(mark.exists())
        self.assertTrue(self.answer(qid, 'allow')['ok'], 'and then it takes the answer')
        self.assertEqual(self.decision(box)['behavior'], 'allow')

    def test_a_prompt_that_can_never_be_read_is_over_when_its_day_is(self):
        mark = self.sb._gate_dir() / f'{SID_A}.q-000000000000.open'
        mark.touch()
        with mock.patch.object(self.sb, '_gate_read', side_effect=PermissionError(13, 'Permission denied')):
            self.sb.gate_opens(time.time() + self.sb.GATE_HOLD - 60)
            self.assertTrue(mark.exists())
            self.sb.gate_opens(time.time() + self.sb.GATE_HOLD + 60)
        self.assertFalse(mark.exists())

    def test_a_file_that_is_busy_for_a_moment_costs_no_answer(self):
        for end in ('.answer.json', '.taken.json', 'q'):
            with self.subTest(end):
                box, qid = self.ask()
                left = self.busy(f'{qid}.json' if end == 'q' else end, 2)
                self.assertTrue(self.answer(qid, 'allow')['ok'])
                self.assertEqual(self.decision(box), {'behavior': 'allow'})
                self.assertEqual(left[0], 0)

    def test_a_late_tap_never_reaches_the_next_prompt(self):
        box, old = self.ask()
        self.answer(old, 'deny')
        self.decision(box)
        box, new = self.ask()  # the very same command, asked again
        self.assertNotEqual(old, new)
        self.assertFalse(self.answer(old, 'allow')['ok'])
        for bad in ('q-' + '0' * 32, '../../x', None, 5, new[:-1]):
            self.assertFalse(self.answer(bad, 'allow')['ok'])
        self.assertFalse(self.sb.rpc({'verb': 'answer', 'sid': SID_B, 'id': new, 'choice': 'allow'}, time.time(), agents=self.agents())['ok'])
        time.sleep(0.1)
        self.assertTrue(box['t'].is_alive(), 'the new prompt still waits')
        self.assertTrue(self.answer(new, 'deny')['ok'])
        self.assertEqual(self.decision(box)['behavior'], 'deny')

    def test_the_waiting_process_checks_the_answer_itself(self):
        # an answer file nobody checked, as if the rest of the helper were wrong: each has one thing off
        good = lambda qid, rec: {'id': qid, 'sid': SID_A, 'digest': rec['digest'], 'choice': 'allow', 'n': 'x', 'at': time.time()}
        for off in ({'id': 'q-' + '1' * 32}, {'sid': SID_B}, {'digest': 'f' * 64}, {'choice': 'approve'}, {'choice': 'yes'}, {'choice': None}):
            box, qid = self.ask()
            rec = self.sb._jget(self.sb._gate_file(qid))
            self.sb._gate_put(self.sb._gate_file(qid, '.answer'), dict(good(qid, rec), **off))
            self.assertIsNone(self.decision(box), off)
        box, qid = self.ask()  # an old one is thrown away and the prompt goes on waiting
        rec = self.sb._jget(self.sb._gate_file(qid))
        self.sb._gate_put(self.sb._gate_file(qid, '.answer'), dict(good(qid, rec), at=time.time() - 60))
        until(lambda: not self.sb._gate_file(qid, '.answer').exists(), 'the old answer is thrown away')
        self.assertTrue(box['t'].is_alive())
        self.sb._gate_put(self.sb._gate_file(qid, '.answer'), good(qid, rec))
        self.assertEqual(self.decision(box), {'behavior': 'allow'})

    def test_an_answer_nobody_took_is_taken_back(self):
        self.sb.GATE_TAKE = 0.2
        rec = self.sb.gate_open(self.inp(), time.time(), self.agents)  # written down, and its process hangs
        r = self.answer(rec['id'], 'allow')
        self.assertFalse(r['ok'])
        self.assertIn('still waiting in its terminal', r['error'])
        self.assertFalse(list(self.sb._gate_dir().glob('*.answer*')))
        self.assertFalse(list(self.sb._gate_dir().glob('*.taken*')))

    def test_a_question_goes_back_with_its_own_words(self):
        box, qid = self.ask('AskUserQuestion', QUESTIONS)
        a = self.rpc('asks')['asks'][0]
        self.assertEqual((a['kind'], a['choices'], a['questions'][0]['options'][1]['label']), ('question', ['answer'], 'Blue'))
        for bad in (None, [], [{'pick': [0]}], [{'pick': [0, 1]}, {'pick': [0]}], [{'pick': [5]}, {'pick': [0]}],
                    [{'pick': [True]}, {'pick': [0]}], [{'pick': []}, {'pick': [0]}], [{'pick': [0], 'text': 'x'}, {'pick': [0]}]):
            self.assertFalse(self.answer(qid, 'answer', answers=bad)['ok'], bad)
        self.assertFalse(self.answer(qid, 'allow')['ok'])
        r = self.answer(qid, 'answer', answers=[{'pick': [1]}, {'pick': [1, 0], 'text': 'Shed'}])
        self.assertTrue(r['ok'], r)
        self.assertEqual(self.decision(box), {'behavior': 'allow', 'updatedInput': dict(
            QUESTIONS, answers={'Which color?': 'Blue', 'Which rooms?': 'Hall, Attic, Shed'})})

        self.assertFalse(self.rpc('asks')['asks'])
        self.assertFalse(self.answer(qid, 'answer', answers=[{'pick': [0]}, {'pick': [0]}])['ok'])

    def test_a_plan_is_approved_only_as_it_was_shown(self):
        f = self.tmp / 'plan.md'
        ti = {'plan': '# Plan\n1. Do it', 'planFilePath': str(f)}
        f.write_text(ti['plan'] + '\n')
        box, qid = self.ask('ExitPlanMode', ti)
        self.assertEqual(self.rpc('asks')['asks'][0]['choices'], ['approve', 'keep'])
        self.assertTrue(self.answer(qid, 'approve')['ok'])
        self.assertEqual(self.decision(box), {'behavior': 'allow', 'updatedInput': ti})
        box, qid = self.ask('ExitPlanMode', ti)
        f.write_text('# Plan\n1. Something else')
        self.assertFalse(self.answer(qid, 'approve')['ok'])
        self.assertIsNone(self.decision(box))
        box, qid = self.ask('ExitPlanMode', ti)
        self.assertTrue(self.answer(qid, 'keep', message='Add tests.')['ok'])
        self.assertEqual(self.decision(box), {'behavior': 'deny', 'message': 'Add tests.'})

    def test_what_may_not_be_answered_is_left_alone(self):
        for kw in ({'agent_id': 'a1'}, {'permission_mode': 'dontAsk'}, {'hook_event_name': 'PreToolUse'}, {'session_id': '../x'},
                   {'session_id': SID_B}, {'tool_input': 'x'}, {'tool_name': ''}):
            self.assertIsNone(self.ask(**kw)[1], kw)
        dup = {'questions': [QUESTIONS['questions'][0]] * 2}
        for ti in (dup, {}, {'questions': [{'question': 'x', 'options': 'y'}]}):
            self.assertIsNone(self.ask('AskUserQuestion', ti)[1], ti)
        with mock.patch.dict(os.environ, {'SB_INTERNAL': '1'}):
            self.assertIsNone(self.ask()[1])
        with mock.patch.dict(os.environ):
            os.environ.pop('CLAUDE_JOB_DIR')
            self.assertIsNone(self.ask()[1])
        self.assertEqual(list(self.sb._gate_dir().iterdir()), [])

    def test_a_chat_in_someones_own_terminal_says_so(self):
        self.transcript(SID_A, str(self.root / 'proj'), NOW)
        self.kind = 'interactive'
        self.assertIsNone(self.ask()[1], 'the hook ends at once')
        r = self.rpc('asks')
        self.assertEqual((r['can'], r['why'], r['asks']), (False, 'terminal', []))
        self.assertIn('open in a terminal', r['says'])
        self.assertIn('open in a terminal', self.answer('q-' + '0' * 32, 'allow')['error'])
        self.assertIn('open in a terminal', self.rpc('interrupt')['error'])
        row = lambda: next(s for s in self.sb.rpc({'verb': 'list'}, NOW + 5, agents=self.agents())['sessions'] if s['sid'] == SID_A)
        self.assertEqual(row()['asks_why'], 'terminal')
        self.kind = 'background'  # a background chat with a prompt the hook never held: a subagent's, say
        self.assertEqual(row()['asks_why'], 'prompt')
        self.status = 'idle'
        self.assertNotIn('asks_why', row())

    def test_it_is_off_until_turned_on(self):
        (self.sb.SB_HOME / 'answer.on').unlink()
        with mock.patch.object(self, 'agents', lambda: self.fail('nothing is asked')):
            self.assertIsNone(self.sb.gate_hook(self.inp(), agents=self.agents, ping=lambda: 0))
        r = self.rpc('asks')
        self.assertEqual((r['can'], r['why']), (False, 'off'))

    def test_the_switch_in_settings_turns_it_on_for_claude_alone(self):
        (self.sb.SB_HOME / 'answer.on').unlink()
        self.sb.remember_identity({'claude_answers': True})
        self.assertEqual((self.sb.claude_gate_on(), self.sb.agy_gate_on()), (True, False))
        box, qid = self.ask()
        self.assertEqual(self.rpc('asks')['asks'][0]['id'], qid)
        self.sb.remember_identity({})  # a server that doesn't say so has it off
        self.assertFalse(self.sb.claude_gate_on())
        self.assertIn('is off for that computer', self.answer(qid, 'allow')['error'])
        self.sb.gate_hook_sync('2.1.358', NOW)
        self.threads[-1].join(5)
        self.assertFalse(self.threads[-1].is_alive(), 'the hook let go')
        self.assertFalse(box.get('out'), 'and decided nothing')

    def test_a_long_command_can_only_be_refused(self):
        box, qid = self.ask(ti={'description': 'tidy', 'command': 'x' * 30_000 + '; rm -rf ~'})
        a = self.rpc('asks')['asks'][0]
        self.assertEqual((a['cut'], a['choices']), (True, ['deny']))
        self.assertFalse(self.answer(qid, 'allow')['ok'])
        self.assertTrue(self.answer(qid, 'deny')['ok'])
        self.assertEqual(self.decision(box)['behavior'], 'deny')
        self.assertTrue(self.sb.gate_card('Bash', {'command': 'ls \u202e gpj'})['hidden'])
        self.assertNotIn('hidden', self.sb.gate_card('Bash', {'command': 'ls\n\t-l'}))

    def test_a_chat_that_does_not_wait_gets_no_answer(self):
        box, qid = self.ask()
        self.status = 'busy'
        self.assertFalse(self.answer(qid, 'allow')['ok'])
        self.assertTrue(box['t'].is_alive())
        with mock.patch.object(self.sb, 'claude_agents', lambda: self.sb._NoAgents()):  # Claude Code could not be asked
            r = self.sb.rpc({'verb': 'answer', 'sid': SID_A, 'id': qid, 'choice': 'allow'}, time.time())
        self.assertEqual(r['error'], self.sb.AGENTS_UNKNOWN)

    def test_the_hook_lets_go_when_claude_does_not_show_a_prompt(self):
        self.sb.GATE_SHOWN, self.status = 0.1, 'busy'
        box, qid = self.ask()
        self.assertIsNone(self.decision(box))
        self.assertFalse(self.answer(qid, 'allow')['ok'])

    def test_answered_in_the_terminal_closes_it(self):
        ti, use = {'command': 'ls'}, lambda i: {'type': 'tool_use', 'id': i, 'name': 'Bash', 'input': {'command': 'ls'}}
        done = lambda i: user('2026-10-01T00:00:09Z', [{'type': 'tool_result', 'tool_use_id': i, 'content': 'ok'}])
        said = lambda i: dict(assistant('2026-10-01T00:00:05Z'), message={'role': 'assistant', 'content': [use(i)]})
        tp = write_transcript(self.tmp, [said('t1'), done('t1'), said('t2')])  # the same command ran once before
        box, qid = self.ask(ti=ti, transcript_path=tp)
        time.sleep(0.1)
        self.assertTrue(box['t'].is_alive(), "the earlier run's result is not this one's")
        with open(tp, 'a') as f:
            f.write(json.dumps(done('t2')) + '\n')
        self.assertIsNone(self.decision(box))
        self.assertEqual(self.answer(qid, 'allow')['error'], self.sb.GATE_GONE)

    def test_terminal_result_wins_when_the_hook_sees_both_on_one_tick(self):
        sb = self.sb
        def both():
            rec, = sb.gate_opens(time.time(), SID_A)
            sb._jput(sb._gate_file(rec['id'], '.answer'), {'at': time.time(), 'choice': 'allow'})
        with mock.patch.object(sb, '_gate_results', side_effect=[set(), {'finished'}]), \
                mock.patch.object(sb, 'gate_output') as output:
            self.assertIsNone(sb.gate_hook(self.inp(), agents=self.agents, ping=both))
            output.assert_not_called()

    def test_the_chat_moving_on_closes_it(self):
        for ev in ('Stop', 'UserPromptSubmit', 'SessionStart', 'SessionEnd'):
            box, qid = self.ask()
            self.sb.gate_moved({'hook_event_name': ev, 'session_id': SID_B})
            self.sb.gate_moved({'hook_event_name': ev, 'session_id': SID_A, 'agent_id': 'a1'})
            self.assertTrue(self.sb.gate_opens(time.time(), SID_A))
            self.sb.gate_moved({'hook_event_name': ev, 'session_id': SID_A})
            self.assertIsNone(self.decision(box), ev)
            self.assertFalse(self.answer(qid, 'allow')['ok'])

    def test_a_day_later_it_is_closed(self):
        now = [NOW]
        out = self.sb.gate_hook(self.inp(), clock=lambda: now[0], sleep=lambda s: now.__setitem__(0, now[0] + 3600), agents=self.agents, ping=lambda: 0)
        self.assertIsNone(out)
        self.assertGreaterEqual(now[0], NOW + 86400)
        self.assertGreater(self.sb.GATE_TIMEOUT, self.sb.GATE_HOLD)

    def test_a_waiting_process_that_died_leaves_nothing_to_answer(self):
        rec = self.sb.gate_open(self.inp(), time.time(), self.agents)
        with mock.patch.object(self.sb, '_pid_alive', lambda pid: False):
            self.assertEqual(self.rpc('asks')['asks'], [])
            self.assertFalse(self.answer(rec['id'], 'allow')['ok'])

    def test_only_a_claude_code_this_was_checked_with_is_held(self):
        for v, held in (('2.1.357', False), (None, False), ('2.0.999', False), ('2.1.358', True), ('2.1.359', True), ('2.2', True)):
            with mock.patch.object(self.sb, 'claude_version', lambda: v):
                box, qid = self.ask()
            self.assertEqual(bool(qid), held, v)
            self.let_go()
        # the chat may still run the version from before an update: its own transcript says which
        for v, held in (('2.1.357', False), ('2.1.358', True), ('2.1.358-beta', False), ('2.1.359', True)):
            tp = write_transcript(self.tmp, [dict(user('2026-10-01T00:00:01Z', 'hi'), version=v)])
            self.assertEqual(bool(self.ask(transcript_path=tp)[1]), held, v)
            row = self.sb.gate_row({'kind': 'background', 'status': 'waiting'}, [], tp)
            self.assertEqual(row['asks_why'], 'prompt' if held else 'version')
            self.let_go()

    def test_a_prompt_approved_in_the_terminal_closes_while_its_command_still_runs(self):
        self.sb.GATE_SHOWN, self.sb.GATE_AGAIN = 0.05, 0.05
        box, qid = self.ask()
        time.sleep(0.4)
        self.assertTrue(box['t'].is_alive(), 'it waits for as long as the chat does')
        with mock.patch.object(self, 'agents', lambda: self.sb._NoAgents()):  # Claude Code could not be asked for a while
            time.sleep(0.4)
        self.assertTrue(box['t'].is_alive())
        self.status = 'busy'  # approved in the terminal: no result until the command ends
        self.assertIsNone(self.decision(box))
        self.assertEqual(self.answer(qid, 'allow')['error'], self.sb.GATE_GONE)

    def test_an_answer_the_prompt_did_not_take_is_not_called_done(self):
        self.sb.GATE_SURE = 0.2
        real, tp = self.agents, write_transcript(self.tmp, [])
        # approved in the terminal a moment ago; the chat waits on something else now
        with mock.patch.object(self, 'agents', lambda: [dict(real()[0], status='waiting')]):
            box, qid = self.ask(ti={'command': 'ls'}, transcript_path=tp)
            for _ in range(2):  # sending it again does not make it so
                r = self.answer(qid, 'deny')
                self.assertFalse(r['ok'], r)
                self.assertIn('still shows as waiting', r['error'])
            self.assertEqual(self.decision(box)['behavior'], 'deny')
            use = {'type': 'tool_use', 'id': 't1', 'name': 'Bash', 'input': {'command': 'ls'}}
            with open(tp, 'a') as f:  # the transcript shows it: done, though the chat asks the next thing already
                f.write(json.dumps(dict(assistant('2026-10-01T00:00:05Z'), message={'role': 'assistant', 'content': [use]})) + '\n')
                f.write(json.dumps(user('2026-10-01T00:00:09Z', [{'type': 'tool_result', 'tool_use_id': 't1', 'content': 'no'}])) + '\n')
            self.assertTrue(self.answer(qid, 'deny')['ok'])

    def test_interrupt_stops_the_chat_when_its_answer_did_not(self):
        self.sb.GATE_SURE = 0.2
        real = self.agents
        for status in ('waiting', 'busy'):  # the request was settled in the terminal before
            with mock.patch.object(self, 'agents', lambda: [dict(real()[0], status='waiting' if self.sb.gate_opens(time.time()) else status)]):
                box, _ = self.ask()
                self.assertEqual(self.rpc('interrupt')['how'], 'stop', status)
                self.decision(box)

    def test_the_hook_ends_with_the_claude_code_it_belongs_to(self):
        # Claude Code starts it through a shell, and that shell stays: the parent says nothing
        claude, asked = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(60)']), []
        self.addCleanup(claude.wait)
        self.addCleanup(claude.kill)
        self.sb.find_claude_pid = lambda pid, table: asked.append(pid) or claude.pid
        for win in (False, True):
            with mock.patch.object(self.sb, 'IS_WIN', win), mock.patch.object(self.sb, '_pid_alive_win', lambda pid: claude.poll() is None):
                box, qid = self.ask()
                time.sleep(0.1)
                if not win:
                    self.assertTrue(box['t'].is_alive())
                    claude.kill()
                    claude.wait()
                self.assertIsNone(self.decision(box))
        self.assertEqual(set(asked), {os.getpid()})

    def test_an_answer_called_not_sent_never_goes_in_later(self):
        self.sb.GATE_TAKE = 0.1  # Windows: a file someone has open can't be renamed
        rec, real, tries = self.sb.gate_open(self.inp(), time.time(), self.agents), os.rename, []

        def rename(a, b):
            if str(a).endswith('.answer.json') and len(tries) < 5:
                tries.append(1)
                raise PermissionError(13, 'in use')
            return real(a, b)
        with mock.patch.object(os, 'rename', rename):
            self.assertIn('still waiting in its terminal', self.answer(rec['id'], 'allow')['error'])
        self.assertFalse(list(self.sb._gate_dir().glob('*.answer*')))

    def test_the_short_form_says_when_it_is_not_all(self):
        def short(tool, ti):
            _, qid = self.ask(tool, ti)
            a = self.sb.gate_row(self.agents()[0], self.sb.gate_opens(time.time()))['asks'][0]
            self.let_go()
            return a
        a = short('Bash', {'command': 'ls -l', 'description': 'List', 'timeout': 5})
        self.assertEqual((a['line'], a['choices']), ('ls -l', ['allow', 'deny']))
        self.assertFalse({'more', 'hidden', 'cut'} & set(a))
        for tool, ti, line in (('Bash', {'command': 'ls # list files\nrm -rf ~/x'}, 'ls # list files \u23ce rm -rf ~/x'),
                               ('Bash', {'command': 'echo ' + 'y' * 300}, ('echo ' + 'y' * 300)[:159] + '\u2026'),
                               ('Bash', {'command': 'ls', 'dangerouslyDisableSandbox': True}, 'ls'),
                               ('Edit', {'file_path': '/a', 'old_string': 'x', 'new_string': 'y'}, '/a')):
            a = short(tool, ti)
            self.assertEqual((a['line'], a.get('more'), a['choices']), (line, True, ['deny']))
        a = short('mcp__db__run', {'path': 'readme.txt', 'sql': 'DROP TABLE x'})
        self.assertEqual((a['line'], a['choices']), ('path: readme.txt, sql: DROP TABLE x', ['allow', 'deny']))
        a = short('Bash', {'command': 'ls \u202e gpj'})
        self.assertEqual((a['hidden'], a['choices']), (True, ['deny']))
        self.assertTrue(short('Bash', {'command': 'x' * 30_000})['cut'])
        self.assertEqual(short('ExitPlanMode', {'plan': '# Plan\n1. Do it'})['choices'], ['keep'])
        self.assertEqual(short('AskUserQuestion', QUESTIONS)['choices'], ['answer'])
        _, qid = self.ask('Edit', {'file_path': '/a', 'old_string': 'x', 'new_string': 'y'})
        self.assertEqual(self.rpc('asks')['asks'][0]['choices'], ['allow', 'deny'])  # the full text is there to read

    def test_characters_that_do_not_show_are_flagged(self):
        for c in '\u3164\u115f\u1160\uffa0\u2800\ufe0f\u034f\u00a0\u2003\u200b\u202e\U000e0041':
            self.assertTrue(self.sb.gate_card('Bash', {'command': f'ls{c}-l'}).get('hidden'), hex(ord(c)))
        self.assertNotIn('hidden', self.sb.gate_card('Bash', {'command': 'echo "caf\u00e9 \u65e5\u672c \U0001f600"\n\tls'}))

    def test_interrupt(self):
        box, _ = self.ask()
        self.assertIn('question', self.rpc('interrupt', by=BY, voice=True)['error'])
        self.assertEqual(self.rpc('interrupt', by=BY)['how'], 'prompt')
        d = self.decision(box)
        self.assertEqual((d['behavior'], d['interrupt']), ('deny', True))
        self.status = 'busy'
        self.assertEqual(self.rpc('interrupt')['how'], 'stop')
        self.status = 'idle'
        self.assertEqual(self.rpc('interrupt')['how'], 'nothing')

    def test_old_requests_are_tidied(self):
        box, qid = self.ask()
        self.answer(qid, 'allow')
        self.decision(box)
        self.sb.gate_prune(time.time())
        self.assertEqual(len(self.rpc('asks')['past']), 1)
        self.sb.gate_prune(time.time() + 31 * 86400)
        self.assertEqual(list(self.sb._gate_dir().iterdir()), [])


@unittest.skipIf(os.name == 'nt', 'the fake claude is a shell script')
class ShutFolderTest(AnswerBase):
    """#631: the folder of questions was made by an administrator over SSH, so this helper can't write in it."""
    def why(self):
        self.transcript(SID_A, str(self.root / 'proj'), time.time())
        with mock.patch.object(self.sb, 'gate_opens', lambda *a, **kw: []):
            r = self.rpc('asks')
        return r['why'], r['says']

    def test_the_question_is_shown_all_the_same(self):
        d = self.sb._gate_dir()
        (d / 'q-old.taken.json').write_text('{}')
        shut_dir(self, d)
        box, qid = self.ask()
        self.assertTrue(qid, 'the hook let the question go')
        self.assertTrue(self.answer(qid, 'allow')['ok'])
        self.assertEqual(self.decision(box), {'behavior': 'allow'})
        d.chmod(0o700)
        self.assertEqual([f.name for f in d.iterdir()], ['q-old.taken.json'], 'what was in the old one is kept')
        self.assertIn('questions are in asks-2 now', (self.sb.SB_HOME / 'sb.log').read_text(encoding='utf-8'))

    def test_two_at_once_keep_both_questions(self):
        d = self.sb._gate_dir()
        shut_dir(self, d)
        recs = [{'id': f'q-{i:032x}', 'sid': SID_A} for i in range(8)]
        said = []
        ts = [threading.Thread(target=lambda r=r: said.append(self.sb.gate_write(r))) for r in recs]
        [t.start() for t in ts]
        [t.join(30) for t in ts]
        self.assertEqual(said, [None] * 8)
        self.assertEqual(len(list(self.sb._gate_dir().glob('*.open'))), 8)
        [f.unlink() for f in self.sb._gate_dir().glob('*.open')]

    def test_when_nothing_helps_the_chat_says_why(self):
        d = self.sb._gate_dir()
        shut_dir(self, d)
        new = d.with_name('asks-2')
        new.mkdir()
        shut_dir(self, new)
        self.assertEqual(self.ask()[1], None)
        why, says = self.why()
        self.assertEqual(why, 'unshown')
        self.assertIn(self.sb.GATE_UNSHOWN, says)
        self.assertIn(f"This computer can't write in {new}.", says)
        self.assertIn("can't write in", (self.sb.SB_HOME / 'sb.log').read_text(encoding='utf-8'))
        new.chmod(0o700)
        self.assertTrue(self.ask()[1])  # the next one is fine, and what was said is over
        self.let_go()
        self.assertEqual(self.why()[0], 'prompt')

    def test_a_question_that_waits_in_the_first_folder_stays_open(self):
        box, qid = self.ask()
        d = self.sb._gate_dir()
        with mock.patch.object(self.sb, 'gate_move'):  # whoever has it doesn't know the second folder
            d.with_name('asks-2').mkdir()
            self.assertEqual([r['id'] for r in self.sb.gate_opens(time.time())], [qid])
            self.assertTrue(self.answer(qid, 'allow')['ok'])
            self.assertEqual(self.decision(box), {'behavior': 'allow'})
        self.assertEqual([p['id'] for p in self.rpc('asks')['past']], [qid])

    def test_whoever_has_a_question_in_the_first_folder_brings_it_over(self):
        box, qid = self.ask()
        new = self.sb._gate_dir().with_name('asks-2')
        new.mkdir()
        until(lambda: (new / f'{SID_A}.{qid}.open').exists(), 'it is in the second one')
        until(lambda: not (new.with_name('asks') / f'{qid}.json').exists(), 'and not in the first')
        self.assertEqual([r['id'] for r in self.sb.gate_opens(time.time())], [qid])
        self.assertTrue(self.answer(qid, 'deny')['ok'])
        self.assertEqual(self.decision(box)['behavior'], 'deny')

    def test_an_old_reason_goes_when_the_chat_moves_on(self):
        self.sb._jput(self.sb._gate_unshown(SID_A), {'why': 'Full.'})
        self.assertEqual(self.why()[0], 'unshown')
        self.sb.gate_moved({'hook_event_name': 'Stop', 'session_id': SID_A})
        self.assertEqual(self.why()[0], 'prompt')

    def test_the_first_folder_is_tidied_too(self):
        d, now = self.sb._gate_dir(), time.time()
        d.with_name('asks-2').mkdir()
        for x in (d, d.with_name('asks-2')):
            for age in (29, 31):
                (x / f'{age}.json').touch()
                os.utime(x / f'{age}.json', (now - age * 86400,) * 2)
        self.sb.gate_prune(now)
        self.assertEqual([[f.name for f in x.iterdir()] for x in (d, d.with_name('asks-2'))], [['29.json']] * 2)

    def test_on_windows_a_new_folder_takes_what_its_parent_allows(self):
        real, modes = Path.mkdir, []

        def mkdir(p, mode=0o777, **kw):
            modes.append((p.name, mode))
            return real(p, **kw)
        for win, mode in ((True, 0o777), (False, 0o700)):
            modes.clear()
            with mock.patch.object(self.sb, 'IS_WIN', win), mock.patch.object(Path, 'mkdir', mkdir):
                self.sb._gate_dir()
            self.assertIn(('asks', mode), modes)


@unittest.skipIf(os.name == 'nt', 'the fake claude is a shell script')
class HookProcessTest(AnswerBase):
    """The hook as Claude Code runs it: its own process, the prompt on stdin, the answer on stdout."""
    def start(self, body='[{"sessionId": "%s", "id": "aaaaaaaa", "kind": "background", "status": "waiting", "pid": 5}]' % SID_A, stdin=None):
        bin_ = self.tmp / 'bin'
        bin_.mkdir(exist_ok=True)
        (bin_ / 'claude').write_text(f"#!/bin/sh\n[ \"$1\" = --version ] && echo 2.1.358 && exit\ncat <<'EOT'\n{body}\nEOT\n")
        (bin_ / 'claude').chmod(0o755)
        env = dict(os.environ, PATH=f'{bin_}:{os.environ["PATH"]}', SB_SERVER='http://127.0.0.1:9', PYTHONDONTWRITEBYTECODE='1')
        p = subprocess.Popen([sys.executable, str(ROOT / 'agent' / 'sb.py'), 'hook-ask'], stdin=subprocess.PIPE,
                             stdout=subprocess.PIPE, text=True, env=env)
        p.stdin.write(json.dumps(self.inp()) if stdin is None else stdin)
        p.stdin.close()
        self.addCleanup(p.stdout.close)
        self.addCleanup(p.wait)
        self.addCleanup(p.kill)
        return p

    def opened(self):
        for _ in range(1000):
            o = self.sb.gate_opens(time.time(), SID_A)
            if o:
                return o[0]['id']
            time.sleep(0.01)
        self.fail('no request')

    def test_one_answer_comes_out_of_its_own_process(self):
        a = self.start()
        first = self.opened()
        b = self.start()
        for _ in range(1000):
            ids = [r['id'] for r in self.sb.gate_opens(time.time(), SID_A)]
            if len(ids) == 2:
                break
            time.sleep(0.01)
        second = next(i for i in ids if i != first)
        self.sb.GATE_SURE = 0.2
        self.assertIn('went in', self.answer(second, 'allow')['error'])  # the chat still waits, on the other one
        self.assertEqual(json.loads(b.stdout.read())['hookSpecificOutput']['decision'], {'behavior': 'allow'})
        self.assertEqual(b.wait(10), 0)
        self.assertIsNone(a.poll(), 'the other prompt still waits')
        self.assertTrue(self.answer(first, 'deny')['ok'])
        self.assertEqual(json.loads(a.stdout.read())['hookSpecificOutput']['decision']['behavior'], 'deny')

    def test_a_killed_process_or_a_bad_prompt_says_nothing(self):
        p = self.start()
        qid = self.opened()
        p.kill()
        p.wait()
        self.assertFalse(self.answer(qid, 'allow')['ok'])
        self.assertEqual(p.stdout.read(), '')
        for kw in ({'stdin': '{bad'}, {'stdin': ''}, {'stdin': '[]'}, {'body': 'oops'}):
            p = self.start(**kw)
            self.assertEqual((p.stdout.read(), p.wait(20)), ('', 0), kw)


class HookInstallTest(RpcBase):
    def setUp(self):
        super().setUp()
        self.on = self.sb.SB_HOME / 'answer.on'
        self.on.parent.mkdir(parents=True, exist_ok=True)
        self.on.touch()

    def test_the_waiting_hook_is_there_only_while_answering_is_on(self):
        mine = {'matcher': 'Bash', 'hooks': [{'type': 'command', 'command': 'my-own'}]}
        merge = lambda s: self.sb.merge_settings(s, '/h/sb.py', 'python3')
        with mock.patch.object(self.sb, 'IS_WIN', False), mock.patch.object(self.sb, 'claude_version', lambda: '2.1.358'):
            self.on.unlink()
            self.assertNotIn('PermissionRequest', merge({})['hooks'])
            self.on.touch()
            s = merge(merge({'hooks': {'PermissionRequest': [mine]}}))
            self.assertEqual(s['hooks']['PermissionRequest'], [mine, {'hooks': [
                {'type': 'command', 'command': '[ ! -f /h/sb.py ] || exec python3 /h/sb.py hook-ask', 'timeout': self.sb.GATE_TIMEOUT}]}])
            self.on.unlink()  # turned off: the next install takes ours out, and only ours
            self.assertEqual(merge(s)['hooks']['PermissionRequest'], [mine])

    def folders(self, *settings):
        """The default account's Claude folder and a second one, each with these settings."""
        self.sb.SB_HOME, out = self.cdir / 'switchboard', []  # as it is installed
        for n, s in enumerate(settings):
            d = self.cdir if not n else self.tmp / f'account{n}'
            d.mkdir(parents=True, exist_ok=True)
            (d / 'settings.json').write_text(json.dumps(s))
            out.append((f'a{n}', d, d / '.claude.json'))
        fold = mock.patch.object(self.sb, 'account_folders', lambda: out)
        fold.start()
        self.addCleanup(fold.stop)
        return lambda n: json.loads((out[n][1] / 'settings.json').read_text())

    def switch(self, on, version='2.1.358'):
        self.sb.remember_identity({'claude_answers': on})
        self.sb.gate_hook_sync(version, NOW)

    def test_the_switch_in_settings_puts_the_hook_in_and_takes_only_ours_out(self):
        self.on.unlink()
        mine = {'matcher': 'Bash', 'hooks': [{'type': 'command', 'command': 'my-own'}]}
        with mock.patch.object(self.sb, 'claude_version', lambda: '2.1.358'):
            ours = self.sb.merge_settings({'model': 'opus', 'hooks': {'PermissionRequest': [mine]}}, '/h/sb.py', 'python3')
        plain = self.sb.merge_settings({}, '/h/sb.py', 'python3')
        get = self.folders(ours, plain, {'model': 'opus'})
        mocked = mock.patch.object(self.sb, 'cfg_write', side_effect=self.sb.cfg_write)
        with mocked as wrote:
            self.switch(False)
            wrote.assert_not_called()
            self.switch(True)
            for n in (0, 1):
                self.assertIn('hook-ask', json.dumps(get(n)['hooks']['PermissionRequest']))
            self.assertEqual(get(0)['hooks']['PermissionRequest'][0], mine)
            self.assertEqual(get(2), {'model': 'opus'}, 'Switchboard is not set up in that folder')
            self.assertEqual(wrote.call_count, 2)
            self.switch(True)
            self.assertEqual(wrote.call_count, 2, 'nothing changed, nothing is written')
            self.switch(True, None)
            self.assertEqual(wrote.call_count, 2, 'a version that is not known right now changes nothing')
            self.switch(False)
        self.assertEqual((get(0), get(1)), (ours, plain))

    def test_an_older_claude_code_gets_no_hook_until_it_is_updated(self):
        self.on.unlink()
        get = self.folders(self.sb.merge_settings({}, '/h/sb.py', 'python3'))
        self.switch(True, '2.1.357')
        self.assertNotIn('PermissionRequest', get(0)['hooks'])
        self.switch(True)
        self.assertIn('PermissionRequest', get(0)['hooks'])

    def test_settings_that_cannot_be_read_stay_as_they_are(self):
        get = self.folders(self.sb.merge_settings({}, '/h/sb.py', 'python3'))
        p = self.cdir / 'settings.json'
        p.write_text('{"hooks": ')
        self.switch(True)
        self.assertEqual(p.read_text(), '{"hooks": ')
        with self.assertRaises(ValueError):
            get(0)

    def test_uninstall_takes_it_out(self):
        with mock.patch.object(self.sb, 'claude_version', lambda: '2.1.358'):
            s = self.sb.merge_settings({}, '/h/sb.py', 'python3')
        self.assertIn('PermissionRequest', s['hooks'])
        cdir = self.tmp / 'folder'
        cdir.mkdir()
        (cdir / 'settings.json').write_text(json.dumps(s))
        self.sb.uninstall_folder(cdir)
        self.assertNotIn('sb.py', (cdir / 'settings.json').read_text())

    def test_it_is_installed_only_for_a_claude_code_it_was_checked_with(self):
        for win in (False, True):
            for v, there in (('2.1.357', False), (None, False), ('2.1.358', True), ('2.1.359', True), ('2.2', True)):
                with mock.patch.object(self.sb, 'IS_WIN', win), mock.patch.object(self.sb, 'claude_version', lambda: v):
                    g = self.sb.merge_settings({}, 'C:/h/sb.py', 'python')['hooks'].get('PermissionRequest')
                self.assertEqual(bool(g), there, (win, v))
                if there:  # on Windows a hook that fails says no, unless told not to
                    self.assertEqual(g[0]['hooks'][0].get('onFailure'), 'continue' if win else None)


class MessageTest(JobBase):
    def test_a_message_restarts_the_chat_with_it_line_breaks_and_all(self):
        self.transcript(SID_A, str(self.root / 'proj'), NOW - 60)
        a = {'sessionId': SID_A, 'id': 'aaaaaaaa', 'kind': 'background', 'status': 'idle', 'pid': 5}
        req = {'verb': 'resume', 'sid': SID_A, 'relaunch': True, 'message': True, 'prompt': 'Two things:\n- one\n- two\n'}
        self.assertTrue(self.sb.rpc(req, NOW, agents=[a])['ok'])
        with mock.patch.object(self.sb, 'claude_agents', lambda: [a]):
            self.drain()
        argv = self.launched[0]['argv']
        self.assertEqual(argv[argv.index('--resume') + 1:], [SID_A, 'Two things:\n- one\n- two'])
        self.assertIn(['stop', 'aaaaaaaa'], self.calls)

    def test_a_message_never_cuts_off_a_prompt_or_a_reply(self):
        self.transcript(SID_A, str(self.root / 'proj'), NOW - 60)
        a = {'sessionId': SID_A, 'id': 'aaaaaaaa', 'kind': 'background', 'status': 'idle', 'pid': 5}
        req = {'verb': 'resume', 'sid': SID_A, 'relaunch': True, 'message': True, 'prompt': 'hello'}
        for status, cut, ok in (('waiting', False, False), ('waiting', True, False), ('busy', False, False), ('busy', True, True)):
            self.assertEqual(self.sb.rpc(dict(req, cut=cut), NOW, agents=[dict(a, status=status)])['ok'], ok, (status, cut))
        self.assertFalse(self.sb.rpc(dict(req, prompt=' '), NOW, agents=[a])['ok'])
        jid = self.sb.rpc(req, NOW, agents=[a])['job']
        with mock.patch.object(self.sb, 'claude_agents', lambda: [dict(a, status='waiting')]):  # it asked something since
            self.drain()
        r = self.sb.rpc({'verb': 'job', 'id': jid}, NOW + 6, agents=[a])
        self.assertEqual(r['state'], 'error')
        self.assertIn('asking something', r['error'])


if __name__ == '__main__':
    unittest.main()
