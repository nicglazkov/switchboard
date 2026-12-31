"""Upward messages from sub-chats: tell_parent(text) and automatic delivery to the parent chat."""
import json, threading, time, unittest
from pathlib import Path
from tempfile import mkdtemp
from unittest import mock

from tests.helpers import fresh_sb
from tests.test_sub_chats import APP, Base, FEATURES, FROM, OTHER, Three, chat
import server, subchats


def sent_messages(f, sid=FROM):
    """Prompts delivered to `sid` (Claude/Codex resume or ACP say)."""
    out = []
    for _, req in f.calls:
        if req.get('sid') == sid and req.get('verb') in ('resume', 'say'):
            txt = req.get('prompt') if req['verb'] == 'resume' else req.get('text')
            if txt:
                out.append((req['verb'], txt))
    return out


class Clock:
    def __init__(self, t=None):
        self.t = time.time() if t is None else t

    def __call__(self):
        return self.t

    def step(self, s):
        self.t += s


class UpwardBase(Base):
    def setUp(self):
        super().setUp()
        self.clk = Clock()
        self.make(clock=self.clk)
        # Keep parent idle by default after starting a sub-chat
        self.f.chat(FROM).update(status='idle')

    def tearDown(self):
        subs = getattr(getattr(self.app, 'feat', None), 'subs', None)
        if subs is not None:
            with subs.up_lock:
                t = subs._up_timer
                if t:
                    t.cancel()
        super().tearDown()

    def settle(self):
        """A job is done a moment before its thread is. That thread may still lift a hold, or deliver by the clock from before."""
        end = time.time() + 2
        for t in threading.enumerate():
            if getattr(getattr(t, '_target', None), '__name__', '') == '_drive':
                t.join(max(0, end - time.time()))

    def flush(self, wait=subchats.UP_BATCH_S + 1.0):
        # Wait for any background _schedule_up timer submission to settle first
        for _ in range(200):
            with self.app.feat.subs.up_lock:
                t = self.app.feat.subs._up_timer
                if t:
                    t.cancel()
                submitting = bool(self.app.feat.subs._up_submitting)
            if not submitting:
                break
            time.sleep(0.01)
        self.settle()
        self.app.fleet.poll()
        self.clk.step(wait)
        self.app.feat.subs.collect_up()
        self.app.feat.subs.deliver_up()
        # Wait briefly for background _drive threads and any in-flight upward submission
        for _ in range(200):
            with self.app.jobs_lock:
                open_jobs = [j for j in self.app.jobs.values() if j.get('state') not in ('done', 'error')]
            with self.app.feat.subs.up_lock:
                submitting = bool(self.app.feat.subs._up_submitting)
            if not open_jobs and not submitting:
                break
            time.sleep(0.01)
        self.app.feat.subs._reconcile_up()

    def poll_all(self):
        self.app.fleet.poll()
        self.app.feat.after_poll()

    def spawn(self, **kw):
        self.f.chat(kw.get('sid') or FROM).update(status='busy')
        self.app.fleet.poll()
        r = self.start(**kw)
        did = r['id']
        for _ in range(200):
            with self.app.feat.dispatch.lock:
                rec = dict(self.app.feat.dispatch.d.get(did) or {})
            if rec.get('sid'):
                self.app.fleet.poll()
                return did, rec['sid']
            time.sleep(0.01)
        self.fail(f'sub-chat {did} never got a sid')


class UpwardDeliveryTest(UpwardBase):
    def test_failed_stop_cannot_undo_a_later_stop(self):
        subs = self.app.feat.subs
        first = subs.hold_reports('desk', FROM)
        self.clk.step(1)
        subs.hold_reports('desk', FROM)
        subs.hold_reports('desk', FROM, False, created=first)
        self.assertTrue(subs._reports_held(subchats.ck('desk', FROM), {}))

    def test_app_stop_survives_restart_until_resume(self):
        _, child = self.spawn()
        self.app.post('/api/subchats/tell_parent', {'from': {'machine': 'desk', 'sid': child},
                      'text': 'Review complete', 'id': 'tp-stop-123'})
        target = dict(machine='desk', sid=FROM)
        self.assertTrue(self.app.post('/api/action', dict(target, verb='stop', when='now'))['ok'])
        self.f.chat(FROM).update(status='stopped', state='done')
        self.flush(3600)
        self.make(self.f, self.state, self.clk)
        self.app.feat.subs.up_job_done('older', dict(kind='resume', machine='desk', state='done',
                                                    created=self.clk() - 4000, plan={'req': {'sid': FROM}}))
        self.flush()
        self.assertEqual(sent_messages(self.f), [])
        self.assertTrue(self.app.post('/api/action', dict(target, verb='resume'))['ok'])
        self.flush()
        self.f.chat(FROM).update(status='idle')
        self.flush()
        self.assertEqual(len(sent_messages(self.f)), 1)

    def test_auto_sleep_while_blocked_is_still_wakeable(self):
        _, child = self.spawn()
        self.f.chat(FROM).update(status='stopped', state='stopped', auto_sleep=True)
        self.app.post('/api/subchats/tell_parent', {'from': {'machine': 'desk', 'sid': child},
                      'text': 'Review complete', 'id': 'tp-sleep-123'})
        self.flush()
        self.assertEqual(len(sent_messages(self.f)), 1)

    def test_stopped_parent_keeps_late_reports_until_manual_send(self):
        _, child = self.spawn()
        self.f.chat(child).update(status='idle')
        self.f.reports[child] = {'text': 'Result: late review', 'at': self.clk(), 'open': False}
        self.poll_all()
        self.flush(7200)
        self.f.chat(FROM).update(status='stopped', state='stopped', kind='background')
        self.flush()
        self.assertEqual(sent_messages(self.f), [])
        self.app.message(dict(machine='desk', sid=FROM, text='Continue', id='manual-123'), 'ios', None)
        self.flush()
        self.assertEqual(sent_messages(self.f), [('resume', 'Continue')])
        self.f.chat(FROM).update(status='idle', state='running')
        self.flush()
        self.flush()
        self.assertEqual(len(sent_messages(self.f)), 2)
        self.assertIn('late review', sent_messages(self.f)[1][1])

    def test_second_batch_waits_for_replacement_to_appear(self):
        _, child = self.spawn()
        self.f.chat(FROM).update(status='stopped')
        self.f.fate['job'] = dict(state='done', sid=OTHER)
        for n in range(2):
            self.app.post('/api/subchats/tell_parent', {'from': {'machine': 'desk', 'sid': child},
                          'text': str(n) * 12000, 'id': 'tp-batch-%d' % n})
        self.flush()
        self.flush()
        self.assertEqual(len(sent_messages(self.f)), 1)

    def test_tell_parent_delivers_marked_message_to_idle_parent_and_refuses_top_level(self):
        did, csid = self.spawn(name='Review helper')
        self.f.chat(FROM).update(status='idle')
        # Top-level chat cannot call tell_parent
        with self.assertRaises(server.HttpError) as ctx:
            self.app.post('/api/subchats/tell_parent', {'from': {'machine': 'desk', 'sid': FROM}, 'text': 'Hello?'})
        self.assertEqual(ctx.exception.code, 409)
        # Sub-chat calls tell_parent while still working
        r = self.app.post('/api/subchats/tell_parent', {'from': {'machine': 'desk', 'sid': csid}, 'text': 'Found a bug in auth.py', 'id': 'tp-11111111'})
        self.assertTrue(r['ok'])
        self.assertEqual(r['state'], 'queued')
        self.flush()
        msgs = sent_messages(self.f, FROM)
        self.assertEqual(len(msgs), 1)
        text = msgs[0][1]
        self.assertIn('NOT from the user', text)
        self.assertIn('Review helper', text)
        self.assertIn(did, text)
        self.assertIn('Found a bug in auth.py', text)
        # Same message id is idempotent and never sent a second time
        again = self.app.post('/api/subchats/tell_parent', {'from': {'machine': 'desk', 'sid': csid}, 'text': 'Found a bug in auth.py', 'id': 'tp-11111111'})
        self.assertTrue(again.get('again'))
        self.flush()
        self.assertEqual(len(sent_messages(self.f, FROM)), 1)

    def test_auto_deliver_on_finish_and_exactly_once_across_restart(self):
        did, csid = self.spawn(name='Build check')
        self.f.chat(FROM).update(status='idle')
        self.f.chat(csid).update(status='idle')
        self.f.reports[csid] = {'text': 'Result: all 12 tests passed.', 'at': self.clk(), 'open': False}
        self.poll_all()
        self.flush()
        msgs = sent_messages(self.f, FROM)
        self.assertEqual(len(msgs), 1)
        self.assertIn('Build check', msgs[0][1])
        self.assertIn('finished:', msgs[0][1])
        self.assertIn('all 12 tests passed', msgs[0][1])
        self.assertIn('NOT from the user', msgs[0][1])
        # Repeated polls never deliver it again
        self.f.chat(FROM).update(status='idle')
        self.poll_all()
        self.flush()
        self.assertEqual(len(sent_messages(self.f, FROM)), 1)
        # Server restart on same state_dir never delivers it again
        state, f = self.state, self.f
        self.make(f=f, state=state, clock=self.clk)
        self.f.chat(FROM).update(status='idle')
        self.poll_all()
        self.flush()
        self.assertEqual(len(sent_messages(self.f, FROM)), 1)

    def test_not_delivered_again_when_parent_already_read_with_check(self):
        did, csid = self.spawn(name='Lint check')
        self.f.chat(FROM).update(status='idle')
        self.f.chat(csid).update(status='idle')
        self.f.reports[csid] = {'text': 'Result: zero lint errors.', 'at': self.clk(), 'open': False}
        # Poll detects completion and queues upward event with batch_until = now + UP_BATCH_S
        self.poll_all()
        # Before batch fires, parent reads it with check()
        r = self.check(did)
        self.assertEqual(r['state'], 'done')
        # Now advance past batch window and flush: nothing should be delivered
        self.flush()
        self.assertEqual(sent_messages(self.f, FROM), [])

    def test_auto_deliver_on_failure_and_skip_when_checked(self):
        # Case 1: failed sub-chat delivers automatically when not checked
        did1, csid1 = self.spawn(name='Failing task')
        self.f.chat(FROM).update(status='idle')
        self.f.chat(csid1).update(status='stopped', state='failed')
        self.f.reports[csid1] = {'text': 'ModuleNotFoundError: foo', 'at': self.clk(), 'open': False}
        self.poll_all()
        self.flush()
        msgs = sent_messages(self.f, FROM)
        self.assertEqual(len(msgs), 1)
        self.assertIn('failed:', msgs[0][1])
        self.assertIn('ModuleNotFoundError', msgs[0][1])
        # Case 2: failed sub-chat read via check() is not delivered again
        did2, csid2 = self.spawn(name='Checked failure', task='Second task')
        self.f.chat(FROM).update(status='idle')
        self.f.chat(csid2).update(status='stopped', state='failed')
        self.f.reports[csid2] = {'text': 'boom', 'at': self.clk(), 'open': False}
        self.poll_all()
        self.assertEqual(self.check(did2)['state'], 'failed')
        self.flush()
        self.assertEqual(len(sent_messages(self.f, FROM)), 1)

    def test_sleeping_parent_is_woken_and_working_parent_gets_it_when_reply_ends(self):
        # Sleeping parent (status='stopped') is woken
        did1, csid1 = self.spawn(name='Sleep test')
        self.f.chat(FROM).update(status='stopped')
        self.f.chat(csid1).update(status='idle')
        self.f.reports[csid1] = {'text': 'Result: woke sleeping parent.', 'at': self.clk(), 'open': False}
        self.poll_all()
        self.flush()
        msgs = sent_messages(self.f, FROM)
        self.assertEqual(len(msgs), 1)
        self.assertIn('woke sleeping parent', msgs[0][1])
        self.assertTrue(next(r for _, r in self.f.calls if r['verb'] == 'resume')['agreed'])  # nobody is there for the cold chat guard
        # Working parent (status='busy') is NOT interrupted while replying; gets update once idle
        did2, csid2 = self.spawn(name='Wait for reply', task='Another task')
        self.f.chat(FROM).update(status='busy')
        self.f.chat(csid2).update(status='idle')
        self.f.reports[csid2] = {'text': 'Result: waited until idle.', 'at': self.clk(), 'open': False}
        self.poll_all()
        self.flush()
        self.assertEqual(len(sent_messages(self.f, FROM)), 1)  # still busy -> not delivered yet
        self.f.chat(FROM).update(status='idle')
        self.flush(0)
        msgs = sent_messages(self.f, FROM)
        self.assertEqual(len(msgs), 2)
        self.assertIn('waited until idle', msgs[1][1])

    def typing(self):
        self.f.features = FEATURES + ['busy_send', 'idle_send']
        self.f.work[FROM] = {'live': True, 'replying': True}
        return lambda: [r['text'] for _, r in self.f.calls if r['verb'] == 'busy_send' and r['sid'] == FROM]

    def test_a_working_claude_parent_gets_the_report_during_its_reply(self):
        typed = self.typing()
        did, sid = self.spawn()
        self.f.chat(FROM).update(status='waiting')  # a question is open there
        self.f.chat(sid).update(status='idle')
        self.f.reports[sid] = {'text': 'Result: mid reply.', 'at': self.clk(), 'open': False}
        self.poll_all()
        self.flush()
        self.assertEqual((typed(), sent_messages(self.f)), ([], []))
        self.f.chat(FROM).update(status='busy')
        self.flush(0)
        self.assertEqual((len(typed()), sent_messages(self.f)), (1, []))
        self.assertIn('Result: mid reply.', typed()[0])
        self.assertIn('Message from sub-chat', typed()[0])
        self.flush(3600)
        self.assertEqual(len(typed()), 1)

    def test_a_working_codex_parent_gets_it_too_and_never_with_an_older_helper(self):
        for new in (False, True):
            with self.subTest(new=new):
                self.f.features = FEATURES + ['busy_send', 'idle_send', *(['codex_send'] if new else [])]
                parent = ('c1' if new else 'c0') * 4 + '-1111-2222-3333-444444444444'
                self.f.rows['desk'].append(chat(parent, agent='codex', status='busy', account='openai',
                                                now={'approval': 'never', 'sandbox': 'danger-full-access'}))
                self.f.work[parent] = {'live': True, 'replying': True}
                self.app.fleet.poll()
                did, sid = self.spawn(sid=parent, name='Codex child', agent='codex', task='Check codex')
                self.app.post('/api/subchats/tell_parent', {'from': {'machine': 'desk', 'sid': sid}, 'text': 'Half way'})
                self.flush()
                typed = [r['text'] for _, r in self.f.calls if r['verb'] == 'busy_send' and r['sid'] == parent]
                self.assertEqual((len(typed), sent_messages(self.f, parent)), (int(new), []))

    def test_a_parent_that_waits_in_check_reads_the_report_there(self):
        typed = self.typing()
        did, sid = self.spawn()
        self.check(did)
        self.f.chat(sid).update(status='idle')
        self.f.reports[sid] = {'text': 'Result: read there.', 'at': self.clk(), 'open': False}
        self.poll_all()
        self.flush()
        self.assertEqual(typed(), [])
        self.assertIn('read there', self.check(did)['report'])
        self.flush(3600)
        self.assertEqual(typed(), [])

    def test_the_sender_is_told_once_when_its_message_waits_long(self):
        typed = self.typing()
        did, sid = self.spawn()
        d = self.app.feat.dispatch
        with d.lock:
            d.d[did].update(state='starting', job='late1', told=1, tell={'id': 'm-1', 'text': 'Use blue', 'at': self.clk()},
                            before={'sid': d.d[did].pop('sid'), 'state': 'working'})
        job = dict(kind='message', machine='desk', state='queued', step='waiting', wait_from=self.clk() - 60, note='A draft is in its box.')
        self.app.jobs['late1'] = job
        self.app.feat.subs.collect_up()
        self.assertFalse(self.app.feat.subs.up_pending)
        job['wait_from'] -= subchats.TELL_LATE
        self.assertIn('has not arrived yet. A draft is in its box.', self.check(did)['note'])
        self.clk.step(20)
        for _ in range(3):
            self.app.feat.subs.collect_up()
        self.assertEqual([x['kind'] for x in self.app.feat.subs.up_pending], ['late'])
        self.assertIn('A draft is in its box.', self.app.feat.subs.up_pending[0]['text'])

    def test_close_events_batch_into_one_message(self):
        did1, csid1 = self.spawn(name='Worker A', task='Task A')
        did2, csid2 = self.spawn(name='Worker B', task='Task B')
        self.f.chat(FROM).update(status='idle')
        self.f.chat(csid1).update(status='idle')
        self.f.chat(csid2).update(status='idle')
        self.f.reports[csid1] = {'text': 'Result: A done.', 'at': self.clk(), 'open': False}
        self.f.reports[csid2] = {'text': 'Result: B done.', 'at': self.clk(), 'open': False}
        self.poll_all()
        # Before batch_until expires, neither has been sent yet
        self.assertEqual(sent_messages(self.f, FROM), [])
        # Also a tell_parent arrives within the batch window
        self.app.post('/api/subchats/tell_parent', {'from': {'machine': 'desk', 'sid': csid1}, 'text': 'Extra note from A'})
        self.flush()
        msgs = sent_messages(self.f, FROM)
        self.assertEqual(len(msgs), 1)
        text = msgs[0][1]
        self.assertIn('3 items', text)
        self.assertIn('NOT from the user', text)
        self.assertIn('A done.', text)
        self.assertIn('B done.', text)
        self.assertIn('Extra note from A', text)

    def test_permission_question_parent_redirects_as_no_never_yes(self):
        did, csid = self.spawn(name='Perm test')
        self.f.chat(FROM).update(status='idle')
        # Sub-chat stops at a permission prompt
        self.f.chat(csid).update(status='waiting', needs='Run rm -rf /tmp/x?')
        self.poll_all()
        self.flush()
        msgs = sent_messages(self.f, FROM)
        self.assertEqual(len(msgs), 1)
        text = msgs[0][1]
        self.assertIn('waiting at a prompt', text)
        self.assertIn('no, do this instead', text)
        # Parent calling tell_chat on a waiting permission prompt sends choice='deny' (never 'allow') with its text
        orig_call = self.app._call
        def with_ask(name, req, **kw):
            if req.get('verb') == 'asks' and req.get('sid') == csid:
                return {'ok': True, 'sid': csid, 'asks': [{'id': 'q-' + '1' * 32, 'kind': 'permission', 'choices': ['allow', 'deny']}]}
            return orig_call(name, req, **kw)
        self.f.chat(FROM).update(status='busy')
        self.app.fleet.poll()
        with mock.patch.object(self.app, '_call', with_ask):
            r = self.tell(did, 'Use a temp dir instead')
        self.assertTrue(r['ok'])
        self.assertTrue(r.get('answered'))
        ans_calls = [req for _, req in self.f.calls if req.get('verb') == 'answer' and req.get('sid') == csid]
        self.assertEqual(len(ans_calls), 1)
        self.assertEqual(ans_calls[0]['choice'], 'deny')
        self.assertIn('Use a temp dir instead', ans_calls[0]['message'])
        # Automatic upward delivery still waits while the parent itself sits at a prompt
        self.f.chat(FROM).update(status='waiting')
        self.app.post('/api/subchats/tell_parent', {'from': {'machine': 'desk', 'sid': csid}, 'text': 'Still waiting'})
        self.flush()
        self.assertEqual(len(sent_messages(self.f, FROM)), 1)

    def test_codex_and_acp_parents_receive_upward_messages(self):
        # Codex parent
        codex_parent = 'cc' * 4 + '-1111-2222-3333-444444444444'
        self.f.rows['desk'].append(chat(codex_parent, agent='codex', status='busy', account='openai',
                                        now={'approval': 'never', 'sandbox': 'danger-full-access'}))
        self.app.fleet.poll()
        did, csid = self.spawn(sid=codex_parent, name='Codex child', agent='codex', task='Check codex')
        self.f.chat(codex_parent).update(status='idle')
        self.f.chat(csid).update(status='idle')
        self.f.reports[csid] = {'text': 'Result: codex child done.', 'at': self.clk(), 'open': False}
        self.poll_all()
        self.flush()
        msgs = sent_messages(self.f, codex_parent)
        self.assertEqual(len(msgs), 1)
        self.assertEqual(msgs[0][0], 'resume')
        self.assertIn('codex child done', msgs[0][1])

        # ACP (Antigravity) parent
        agy_parent = 'dd' * 4 + '-1111-2222-3333-444444444444'
        self.f.rows['desk'].append(chat(agy_parent, agent='antigravity', status='busy', account='antigravity'))
        self.app.fleet.poll()
        did2, csid2 = self.spawn(sid=agy_parent, name='Agy child', agent='antigravity', task='Check agy')
        self.f.chat(agy_parent).update(status='idle')
        self.app.post('/api/subchats/tell_parent', {'from': {'machine': 'desk', 'sid': csid2}, 'text': 'Progress from Agy'})
        self.flush()
        msgs2 = sent_messages(self.f, agy_parent)
        self.assertEqual(len(msgs2), 1)
        self.assertEqual(msgs2[0][0], 'say')
        self.assertIn('Progress from Agy', msgs2[0][1])

    def test_oversized_report_is_truncated_under_message_limit(self):
        did, csid = self.spawn(name='Big report')
        self.f.chat(FROM).update(status='idle')
        self.f.chat(csid).update(status='idle')
        self.f.reports[csid] = {'text': 'Result: ' + ('x' * 30_000), 'at': self.clk(), 'open': False}
        self.poll_all()
        self.flush()
        msgs = sent_messages(self.f, FROM)
        self.assertEqual(len(msgs), 1)
        self.assertLessEqual(len(msgs[0][1]), 20_000)
        self.assertIn(f'check("{did}")', msgs[0][1])

    def test_mid_delivery_crash_and_unclear_error_never_duplicate(self):
        did, csid = self.spawn(name='Crash test')
        self.f.chat(FROM).update(status='idle')
        # Queue a tell_parent, simulate server crash AFTER App.message created a job but BEFORE subup.json got job id
        self.app.post('/api/subchats/tell_parent', {'from': {'machine': 'desk', 'sid': csid}, 'text': 'Important finding', 'id': 'tp-crash123'})
        subs = self.app.feat.subs
        with subs.up_lock:
            it = subs.up_pending[0]
            mid = 'u-' + subchats.digest([[it['eid']], 0])[:20]
            it['mid'] = mid
            it['batch_until'] = self.clk() - 1
            subs._save_up()
        # Simulate that a job with that exact `mid` already ran and finished before the crash
        r = self.app.message({'machine': 'desk', 'sid': FROM, 'text': 'already sent', 'when': 'idle', 'id': mid}, 'subchat', None)
        for _ in range(200):
            with self.app.jobs_lock:
                if self.app.jobs[r['job']]['state'] == 'done':
                    break
            time.sleep(0.01)
        before = len(sent_messages(self.f, FROM))
        # Restart server on same state_dir: _reconcile_up matches `mid` to the finished job and marks done without resending
        state, f = self.state, self.f
        self.make(f=f, state=state, clock=self.clk)
        self.f.chat(FROM).update(status='idle')
        self.flush()
        self.assertEqual(len(sent_messages(self.f, FROM)), before)

    def unconfirmed(self, text='The build is green on both systems.'):
        did, csid = self.spawn(name='Crash test')
        self.f.chat(FROM).update(status='idle')
        real = self.app._call

        def call(name, req, *a, **kw):
            r = real(name, req, *a, **kw)
            if req.get('verb') == 'resume' and req.get('sid') == FROM and len(sent_messages(self.f, FROM)) == 1:
                e = server.HttpError(502, 'desk did not answer (timed out)')
                e.maybe_delivered = True
                raise e
            return r
        self.app._call = call
        self.app.post('/api/subchats/tell_parent', {'from': {'machine': 'desk', 'sid': csid}, 'text': text, 'id': 'tp-unsure123'})
        self.flush()
        self.assertEqual(len(sent_messages(self.f, FROM)), 1)
        self.f.chat(FROM).update(status='idle')
        return did, csid

    def test_an_unclear_report_is_named_in_the_next_message_and_never_sent_again(self):
        did, csid = self.unconfirmed()
        self.flush()
        self.assertEqual(len(sent_messages(self.f, FROM)), 1)  # it waits for the next one
        self.app.post('/api/subchats/tell_parent', {'from': {'machine': 'desk', 'sid': csid}, 'text': 'Second finding', 'id': 'tp-second123'})
        self.flush()
        msgs = [t for _, t in sent_messages(self.f, FROM)]
        self.assertEqual(len(msgs), 2)
        self.assertIn('Second finding', msgs[1])
        self.assertIn('could not confirm that it arrived', msgs[1])
        self.assertIn('It began with: "The build is green', msgs[1])
        self.f.chat(FROM).update(status='idle')
        self.make(f=self.f, state=self.state, clock=self.clk)
        self.f.chat(FROM).update(status='idle')
        self.flush(3600)
        self.assertEqual(len(sent_messages(self.f, FROM)), 2)

    def test_word_of_an_unclear_report_goes_alone_after_a_minute(self):
        self.unconfirmed()
        self.flush(subchats.UP_UNSURE_S)
        msgs = [t for _, t in sent_messages(self.f, FROM)]
        self.assertEqual(len(msgs), 2)
        self.assertIn('could not confirm that it arrived', msgs[1])
        self.f.chat(FROM).update(status='idle')
        self.flush(3600)
        self.assertEqual(len(sent_messages(self.f, FROM)), 2)

    def test_loop_protection_caps_ping_pong_and_user_message_resets_it(self):
        did, csid = self.spawn(name='Chatty child')
        self.f.chat(FROM).update(status='idle')
        with mock.patch.object(subchats, 'UP_PAIR_MAX', 2):
            for i in range(2):
                self.f.chat(FROM).update(status='idle')
                r = self.app.post('/api/subchats/tell_parent', {'from': {'machine': 'desk', 'sid': csid}, 'text': f'Update {i}'})
                self.assertTrue(r['ok'])
                self.flush()
            self.assertEqual(len(sent_messages(self.f, FROM)), 2)
            # 3rd message within window is blocked by loop guard (409)
            with self.assertRaises(server.HttpError) as ctx:
                self.app.post('/api/subchats/tell_parent', {'from': {'machine': 'desk', 'sid': csid}, 'text': 'Update 2'})
            self.assertEqual(ctx.exception.code, 409)
            self.assertIn('Too many messages', str(ctx.exception))
            # Duplicate text within SAY_SAME is suppressed before hitting cap (returns again=True)
            self.app.feat.subs.wrote('desk', FROM)  # user steps in -> resets loop counter
            self.f.chat(FROM).update(status='idle')
            r3 = self.app.post('/api/subchats/tell_parent', {'from': {'machine': 'desk', 'sid': csid}, 'text': 'After user message'})
            self.assertTrue(r3['ok'])
            self.flush()
            self.assertEqual(len(sent_messages(self.f, FROM)), 3)
            dup = self.app.post('/api/subchats/tell_parent', {'from': {'machine': 'desk', 'sid': csid}, 'text': 'After user message'})
            self.assertTrue(dup.get('again'))

    def test_helper_exposes_tell_parent_to_claude_codex_and_acp(self):
        sb = fresh_sb(Path(mkdtemp()))
        # Claude (all tools), Codex (CODEX_TOOLS), and ACP (ACP_TOOLS) all expose tell_parent
        for only in (None, sb.CODEX_TOOLS, sb.ACP_TOOLS):
            r = sb.mcp_handle({'jsonrpc': '2.0', 'id': 1, 'method': 'tools/list'}, only=only)
            names = [t['name'] for t in r['result']['tools']]
            self.assertIn('tell_parent', names)
        # mcp_tool('tell_parent') calls POST /api/subchats/tell_parent
        seen = []
        def call(method, path, body=None):
            seen.append((method, path, body))
            return {'ok': True, 'state': 'queued', 'note': 'Queued for the parent chat.'}
        out, bad = sb.mcp_tool('tell_parent', {'text': 'Halfway done'}, call=call, me='desk', sid=OTHER)
        self.assertFalse(bad)
        self.assertEqual(seen[0][0], 'POST')
        self.assertEqual(seen[0][1], '/api/subchats/tell_parent')
        self.assertEqual(seen[0][2]['from'], {'machine': 'desk', 'sid': OTHER})
        self.assertEqual(seen[0][2]['text'], 'Halfway done')
        # Old server returning 404 gives a clear upgrade message
        def old_call(method, path, body=None):
            e = sb.RpcError('not found')
            e.code = 404
            raise e
        out2, bad2 = sb.mcp_tool('tell_parent', {'text': 'Hi'}, call=old_call, me='desk', sid=OTHER)
        self.assertTrue(bad2)
        self.assertIn('update', out2['error'])

    def test_asked_report_delivered_and_still_holds_auto_upward_at_prompt(self):
        did, csid = self.spawn(name='Question child')
        self.f.chat(FROM).update(status='idle')
        self.f.chat(csid).update(status='idle')
        self.f.reports[csid] = {'text': 'Should I keep the old API?', 'at': self.clk(), 'open': False}
        self.poll_all()
        self.flush()
        msgs = sent_messages(self.f, FROM)
        self.assertEqual(len(msgs), 1)
        self.assertIn('ended with a question', msgs[0][1])
        self.assertIn('Should I keep the old API?', msgs[0][1])
        self.assertIn(f'tell_chat("{did}"', msgs[0][1])
        # Automatic upward delivery ('subchat') still holds back if target enters waiting, while parent 'chat' is allowed
        self.f.chat(csid).update(status='waiting')
        self.app.fleet.poll()
        plan = {'req': {'sid': csid}, 'said': [{'by': {'app': 'subchat'}}]}
        with self.assertRaises(server.HttpError) as ctx:
            self.app.feat.subs.still('desk', plan)
        self.assertEqual(ctx.exception.code, 409)
        self.app.feat.subs.still('desk', {'req': {'sid': csid}, 'said': [{'by': {'app': 'chat'}}]})

    def test_parent_stop_does_not_wake_parent_while_unexpected_stop_does(self):
        # Parent-initiated stop: stop_by == 'chat' -> no spurious upward wakeup
        did1, csid1 = self.spawn(name='Parent stopped')
        self.clk.step(5)
        self.f.chat(FROM).update(status='idle')
        self.f.chat(csid1).update(status='stopped')
        self.app.fleet.poll()
        r = self.app.post(f'/api/dispatch/{did1}/stop', {'from': {'machine': 'desk', 'sid': FROM}})
        self.assertEqual(r['state'], 'stopped')
        self.poll_all()
        self.flush()
        self.assertEqual(sent_messages(self.f, FROM), [])
        # Unexpected cut-off (not stopped by parent): delivers upward notice
        did2, csid2 = self.spawn(name='Cut off child', task='Second work')
        self.f.chat(FROM).update(status='idle')
        self.f.chat(csid2).update(status='stopped')
        self.f.reports[csid2] = {'text': 'Halfway through...', 'at': self.clk(), 'open': True}
        self.poll_all()
        self.flush()
        msgs = sent_messages(self.f, FROM)
        self.assertEqual(len(msgs), 1)
        self.assertIn('stopped before finishing', msgs[0][1])
        self.assertIn('Halfway through', msgs[0][1])

    def test_auto_loop_guard_pauses_automatic_wakeups_with_one_notice(self):
        did, csid = self.spawn(name='Looping child')
        subs = self.app.feat.subs
        now = self.clk()
        parent_root = subs._tree_root({'machine': 'desk', 'sid': FROM}, self.app.feat.dispatch._parents())
        with subs.up_lock:
            subs.up_hist[f'{parent_root}->desk/{csid}'] = [now - 10] * subchats.UP_PAIR_MAX
            subs._save_up()
        self.f.chat(FROM).update(status='idle')
        self.f.chat(csid).update(status='idle')
        self.f.reports[csid] = {'text': 'Result: loop turn.', 'at': now, 'open': False}
        self.poll_all()
        self.flush()
        msgs = sent_messages(self.f, FROM)
        self.assertEqual(len(msgs), 1)
        self.assertIn('paused because too many messages went back and forth', msgs[0][1])
        self.assertNotIn('loop turn', msgs[0][1])

    def test_no_replay_after_8_days_and_upgrade_baseline(self):
        # 1) Delivered report never replays after 8 days (or even 36 days past UP_KEEP) because up_delivered is persisted on the task
        did, csid = self.spawn(name='Long lived child')
        self.f.chat(FROM).update(status='idle')
        self.f.chat(csid).update(status='idle')
        self.f.reports[csid] = {'text': 'Result: finished once.', 'at': self.clk(), 'open': False}
        self.poll_all()
        self.flush()
        self.assertEqual(len(sent_messages(self.f, FROM)), 1)
        with self.app.feat.dispatch.lock:
            self.assertTrue(self.app.feat.dispatch.d[did].get('up_delivered'))
        # Advance 8 days and restart server
        self.clk.step(8 * 86400)
        state, f = self.state, self.f
        self.make(f=f, state=state, clock=self.clk)
        self.poll_all()
        self.flush()
        self.assertEqual(len(sent_messages(self.f, FROM)), 1, 'no replay after 8 days')
        # Even after 36 days (past UP_KEEP), task's up_delivered still prevents replay
        self.clk.step(28 * 86400)
        self.make(f=f, state=state, clock=self.clk)
        self.poll_all()
        self.flush()
        self.assertEqual(len(sent_messages(self.f, FROM)), 1, 'no replay even after UP_KEEP expiry')

        # 2) Upgrade with pre-existing finished unread sub-chat and NO subup.json sets baseline and skips old task
        up_state = Path(mkdtemp())
        old_t = self.clk() - 3600
        old_did = 'd-111122223333'
        old_sid = '11112222-3333-4444-5555-666666666666'
        (up_state / 'dispatch.json').write_text(json.dumps({
            old_did: {
                'job': 'j-old', 'from': {'machine': 'desk', 'sid': FROM}, 'machine': 'desk', 'sid': old_sid,
                'task': 'Old work', 'folder': 'p', 'name': 'Old sub', 'created': old_t - 60,
                'state': 'done', 'done_at': old_t, 'report': 'Result: old report.', 'sub': True, 'agent': 'claude',
            }
        }))
        f2 = Three()
        f2.chat(FROM).update(status='idle')
        self.make(f=f2, state=up_state, clock=self.clk)
        self.assertGreaterEqual(self.app.feat.subs.up_baseline, old_t)
        self.poll_all()
        self.flush()
        self.assertEqual(sent_messages(f2, FROM), [], 'pre-upgrade finished task must not replay')
        # A brand-new sub-chat that finishes after upgrade DOES deliver
        did2, csid2 = self.spawn(name='Post-upgrade child')
        self.f.chat(FROM).update(status='idle')
        self.f.chat(csid2).update(status='idle')
        self.clk.step(10)
        self.f.reports[csid2] = {'text': 'Result: new work done.', 'at': self.clk(), 'open': False}
        self.poll_all()
        self.flush()
        msgs = sent_messages(f2, FROM)
        self.assertEqual(len(msgs), 1)
        self.assertIn('new work done', msgs[0][1])

    def test_parent_continuation_handover_and_ambiguous_branch(self):
        did, csid = self.spawn(name='Switched parent child')
        self.f.chat(FROM).update(status='idle')
        self.f.chat(csid).update(status='idle')
        self.f.reports[csid] = {'text': 'Result: ready for parent.', 'at': self.clk(), 'open': False}
        # Handover finished for parent FROM, but new chat NEW_P is NOT listed yet
        new_p = 'bbbbbbbb-1111-2222-3333-444444444444'
        with self.app.jobs_lock:
            self.app.jobs['j-ho'] = {
                'id': 'j-ho', 'kind': 'handover', 'machine': 'desk', 'state': 'done',
                'sid': new_p, 'finished': self.clk(),
                'plan': {'req': {'sid': FROM}, 'from': {'machine': 'desk', 'sid': FROM}},
            }
        self.poll_all()
        self.flush()
        self.assertEqual(sent_messages(self.f, FROM), [], 'must not deliver to old parent while new handover chat is unlisted')
        # still() also blocks queued 'subchat' messages to a switched parent
        plan = {'req': {'sid': FROM}, 'said': [{'by': {'app': 'subchat'}}]}
        with self.assertRaises(server.HttpError) as ctx:
            self.app.feat.subs.still('desk', plan)
        self.assertEqual(ctx.exception.code, 409)
        # Once new_p appears on the list as handover_of=FROM, delivery goes to new_p
        self.f.rows['desk'].append(chat(new_p, status='idle', title='Switched parent', handover_of=FROM))
        self.app.fleet.poll()
        self.app.feat.threads.observe(self.app.fleet.snapshot()['machines'], save=False)
        self.flush()
        self.assertEqual(sent_messages(self.f, FROM), [], 'old parent still never gets it')
        msgs = sent_messages(self.f, new_p)
        self.assertEqual(len(msgs), 1)
        self.assertIn('ready for parent', msgs[0][1])

        # Ambiguous continuation (two chats continuing the same parent) holds report pending
        did2, csid2 = self.spawn(name='Ambiguous child', task='Second task')
        self.f.chat(FROM).update(status='idle')
        self.f.chat(csid2).update(status='idle')
        c1, c2 = 'cccccccc-1111-2222-3333-444444444444', 'dddddddd-1111-2222-3333-444444444444'
        self.f.rows['desk'].append(chat(c1, status='idle', title='Branch 1'))
        self.f.rows['desk'].append(chat(c2, status='idle', title='Branch 2'))
        self.app.feat.threads.record(f'desk/{c1}', f'desk/{FROM}', 'resumed')
        self.app.feat.threads.record(f'desk/{c2}', f'desk/{FROM}', 'resumed')
        # Remove handover job so _now() returns None and _resolve_parent_head checks continuation branches
        with self.app.jobs_lock:
            self.app.jobs.pop('j-ho', None)
        self.f.rows['desk'] = [r for r in self.f.rows['desk'] if r['sid'] != new_p]
        self.f.reports[csid2] = {'text': 'Result: ambiguous check.', 'at': self.clk(), 'open': False}
        self.poll_all()
        self.flush()
        self.assertEqual(sent_messages(self.f, c1), [])
        self.assertEqual(sent_messages(self.f, c2), [])
        self.assertTrue(any('ambiguous check' in x.get('text', '') for x in self.app.feat.subs.up_pending))

    def test_long_tell_parent_preserved_and_large_batch_splits_cleanly(self):
        did, csid = self.spawn(name='Verbose child')
        self.f.chat(FROM).update(status='idle')
        # 12,000-char solo tell_parent arrives completely intact (no 4k truncation!)
        long_msg = 'START-' + ('A' * 11_980) + '-FINISH'
        r = self.app.post('/api/subchats/tell_parent', {'from': {'machine': 'desk', 'sid': csid}, 'text': long_msg, 'id': 'tp-long1111'})
        self.assertTrue(r['ok'])
        self.flush()
        msgs = sent_messages(self.f, FROM)
        self.assertEqual(len(msgs), 1)
        self.assertIn(long_msg, msgs[0][1])
        self.assertNotIn('truncated', msgs[0][1])

        # Three 8,000-char tell_parent messages queued together split across 2 batches at item boundaries, zero text lost
        self.f.calls.clear()
        self.f.chat(FROM).update(status='busy')
        self.app.fleet.poll()
        parts = [f'P{i}-' + (chr(65 + i) * 7990) + f'-END{i}' for i in (1, 2, 3)]
        for i, p in enumerate(parts, 1):
            r = self.app.post('/api/subchats/tell_parent', {'from': {'machine': 'desk', 'sid': csid}, 'text': p, 'id': f'tp-part{i}0000'})
            self.assertTrue(r['ok'])
        self.f.chat(FROM).update(status='idle')
        self.flush()
        # Parent finishes handling batch 1, then becomes idle for batch 2
        self.f.chat(FROM).update(status='idle')
        self.flush()
        msgs = sent_messages(self.f, FROM)
        self.assertEqual(len(msgs), 2, f'expected 2 split batches, got {len(msgs)}')
        combined = '\n'.join(m[1] for m in msgs)
        for p in parts:
            self.assertIn(p, combined)
        self.assertEqual(self.app.feat.subs.up_pending, [])

    def test_pending_and_stalled_updates_wake_the_board_stream(self):
        _, csid = self.spawn(name='Child')
        subs = self.app.feat.subs
        version = self.app.version
        with mock.patch.object(subs, '_schedule_up'):
            subs.tell_parent({'from': {'machine': 'desk', 'sid': csid}, 'text': 'Progress'})
        self.assertGreater(self.app.wait_change(version, 0), version)
        subs.up_pending[0]['job'] = 'lost'
        version = self.app.version
        subs._reconcile_up()
        self.assertGreater(self.app.wait_change(version, 0), version)
        row = next(r for r in self.app.get('/api/sessions')['machines'][0]['sessions'] if r['sid'] == FROM)
        self.assertTrue(row['pending_up'][0]['stalled'])
        with mock.patch.object(self.app, 'bump') as bump:
            subs._reconcile_up()
            bump.assert_not_called()

    def test_board_heads_visit_each_continuation_once(self):
        subs = self.app.feat.subs
        rows = {str(i): ({}, {'started': i}, 'replaced') for i in range(1000)}
        parents = {str(i): (str(i - 1), 'fresh') for i in range(1, 1000)}
        for key in ('a', 'b'):
            rows[key] = ({}, {'started': 1}, 'sessions')
            parents[key] = ('999', 'continued')
        parents['0'] = ('1', 'fresh')  # Old records can form a cycle.
        links = mock.Mock(wraps=parents)
        heads = subs._heads(rows, links)
        self.assertEqual(links.get.call_count, len(rows))
        self.assertEqual(heads['a'], 'a')
        self.assertEqual(heads['999'], 'b')
        self.assertEqual(heads['0'], 'b')
        self.assertEqual(subs._line('1', parents), ['1', '0'])

    def test_unconfirmed_parent_delivery_stays_held(self):
        _, csid = self.spawn(name='Child')
        subs = self.app.feat.subs
        self.f.chat(FROM).update(status='idle')
        self.app.post('/api/subchats/tell_parent', {'from': {'machine': 'desk', 'sid': csid}, 'text': 'Progress'})
        error = server.HttpError(502, 'private reply')
        error.maybe_delivered = True
        with mock.patch.object(subs, '_deliver_to_parent', side_effect=error) as send, mock.patch.object(subs, 'log') as log:
            self.flush()
            self.flush(subchats.UP_STALLED_RETRY + 1)
            send.assert_called_once()
            self.assertNotIn('private reply', str(log.call_args_list))
        self.assertTrue(subs.up_pending[0]['stalled'])
        self.assertTrue(subs.up_pending[0]['mid'])

    def test_missing_parent_receipt_stays_visible(self):
        _, csid = self.spawn(name='Child')
        subs = self.app.feat.subs
        self.f.chat(FROM).update(status='idle')
        self.app.post('/api/subchats/tell_parent', {'from': {'machine': 'desk', 'sid': csid}, 'text': 'Progress'})
        with mock.patch.object(subs, '_deliver_to_parent', return_value={'ok': True}) as send:
            self.flush()
            self.flush(subchats.UP_STALLED_RETRY + 1)
            send.assert_called_once()
        subs.up_pending[0]['job'] = 'lost'
        row = next(r for r in self.app.sessions()['machines'][0]['sessions'] if r['sid'] == FROM)
        self.assertTrue(row['pending_up'][0]['stalled'])

    def test_missing_job_leaves_new_parent_updates_deliverable(self):
        _, csid = self.spawn(name='Child')
        subs = self.app.feat.subs
        self.f.chat(FROM).update(status='idle')
        source = {'machine': 'desk', 'sid': csid}
        self.app.post('/api/subchats/tell_parent', {'from': source, 'text': 'First update'})
        with mock.patch.object(subs, '_deliver_to_parent', return_value={'ok': True, 'job': 'lost'}) as send:
            self.flush()
            send.assert_called_once()
        self.assertTrue(subs.up_pending[0]['stalled'])
        self.app.post('/api/subchats/tell_parent', {'from': source, 'text': 'Second update'})
        self.flush()
        sent = sent_messages(self.f, FROM)
        self.assertEqual(len(sent), 1)
        self.assertIn('Second update', sent[0][1])
        self.assertNotIn('First update', sent[0][1])
        self.assertEqual([x['job'] for x in subs.up_pending], ['lost'])

    def test_read_during_packing_cancels_report(self):
        did, csid = self.spawn(name='Child')
        self.f.chat(FROM).update(status='idle')
        self.f.chat(csid).update(status='idle')
        self.f.reports[csid] = {'text': 'Result: ready', 'at': self.clk(), 'open': False}
        self.poll_all()
        subs = self.app.feat.subs
        pack = subs._pack_up
        def read(items):
            subs.mark_read(did, self.app.feat.dispatch.d[did])
            return pack(items)
        with mock.patch.object(subs, '_pack_up', side_effect=read) as called:
            self.flush()
            called.assert_called_once()
        self.assertEqual(sent_messages(self.f), [])

    def test_old_unsent_parent_message_survives_unrelated_save(self):
        _, csid = self.spawn(name='Child')
        subs = self.app.feat.subs
        self.app.post('/api/subchats/tell_parent', {'from': {'machine': 'desk', 'sid': csid}, 'text': 'Still needed'})
        self.clk.step(subchats.UP_KEEP + 1)
        with subs.up_lock:
            subs._save_up(strict=True)
            self.assertEqual([x['text'] for x in subs.up_pending], ['Still needed'])

    def test_failed_subup_save_rolls_back_enqueue_and_blocks_unpersisted_send(self):
        did, csid = self.spawn(name='Disk error child')
        subs = self.app.feat.subs
        self.f.chat(FROM).update(status='idle')
        # 1) Disk error on tell_parent returns 503 and rolls back pending + recent
        with mock.patch.object(subs.up_mem, 'save', side_effect=OSError('disk full')):
            with self.assertRaises(server.HttpError) as ctx:
                self.app.post('/api/subchats/tell_parent', {'from': {'machine': 'desk', 'sid': csid}, 'text': 'Important update', 'id': 'tp-disk1111'})
            self.assertEqual(ctx.exception.code, 503)
        self.assertEqual(subs.up_pending, [])
        self.assertEqual(subs.up_recent, {})
        # Once disk recovers, same id succeeds cleanly (was rolled back, not falsely deduped)
        r = self.app.post('/api/subchats/tell_parent', {'from': {'machine': 'desk', 'sid': csid}, 'text': 'Important update', 'id': 'tp-disk1111'})
        self.assertTrue(r['ok'])
        self.assertFalse(r.get('again'))
        # 2) Disk error on pre-send mid save in deliver_up aborts submission without sending
        self.clk.step(subchats.UP_BATCH_S + 1.0)
        with mock.patch.object(subs.up_mem, 'save', side_effect=OSError('disk full')):
            subs.deliver_up()
        self.assertEqual(sent_messages(self.f, FROM), [], 'must never submit unpersisted batch')
        self.assertIsNone(subs.up_pending[0].get('mid'))
        # Once disk recovers, deliver_up sends it once
        self.flush()
        msgs = sent_messages(self.f, FROM)
        self.assertEqual(len(msgs), 1)
        self.assertIn('Important update', msgs[0][1])

    def test_loop_guard_counts_batches_once_pauses_without_discard_and_stalled_stays_pending(self):
        subs = self.app.feat.subs
        # 1) 12 siblings delivered in ONE batch count as 1 parent wakeup (not 12)
        now = self.clk()
        parent_root = subs._tree_root({'machine': 'desk', 'sid': FROM}, self.app.feat.dispatch._parents())
        with subs.up_lock:
            subs.up_parent_hist[parent_root] = [now - 10] * (subchats.UP_PARENT_MAX - 2)
            for i in range(12):
                subs.up_pending.append({
                    'eid': f'ev:sib-{i}:0:done:1', 'parent': {'machine': 'desk', 'sid': FROM},
                    'child': {'machine': 'desk', 'sid': f'00000000-0000-0000-0000-{i:012d}', 'id': f'd-sib{i:08d}', 'name': f'Sib {i}', 'agent': 'claude'},
                    'kind': 'done', 'text': f'Sib {i} ok.', 'at': now - 5, 'batch_until': now - 1,
                    'job': None, 'mid': None, 'tries': 0, 'next_at': 0,
                })
            subs._save_up()
        self.f.chat(FROM).update(status='idle')
        self.flush()
        # Only 1 wakeup added -> total UP_PARENT_MAX - 1, still under UP_PARENT_MAX!
        self.assertEqual(len(subs.up_parent_hist[parent_root]), subchats.UP_PARENT_MAX - 1)

        # 2) Pair loop cap pauses item in up_pending (never marks up_done) and delivers once user writes
        self.f.calls.clear()
        did, csid = self.spawn(name='Paused child')
        with subs.up_lock:
            subs.up_hist[f'{parent_root}->desk/{csid}'] = [self.clk() - 5] * subchats.UP_PAIR_MAX
            subs._save_up()
        self.f.chat(FROM).update(status='idle')
        self.f.chat(csid).update(status='idle')
        self.f.reports[csid] = {'text': 'Result: held while paused.', 'at': self.clk(), 'open': False}
        self.poll_all()
        self.flush()
        msgs = sent_messages(self.f, FROM)
        self.assertEqual(len(msgs), 1)
        self.assertIn('paused because', msgs[0][1])
        # Item is still in up_pending with paused=True (NOT discarded into up_done!)
        paused_items = [x for x in subs.up_pending if x.get('paused')]
        self.assertEqual(len(paused_items), 1)
        self.assertNotIn(paused_items[0]['eid'], subs.up_done)
        # User writes in parent -> _clear_up_loop unpauses and report delivers once parent is idle!
        self.f.chat(FROM).update(status='idle')
        subs._clear_up_loop('desk', FROM)
        self.flush()
        msgs = sent_messages(self.f, FROM)
        self.assertEqual(len(msgs), 2)
        self.assertIn('held while paused', msgs[1][1])

        # 3) UP_MAX_TRIES marks item stalled in up_pending (never marks up_done) and surfaces on parent row
        self.f.calls.clear()
        did2, csid2 = self.spawn(name='Stalled child', task='Work 2')
        self.f.chat(FROM).update(status='idle')
        self.f.chat(csid2).update(status='idle')
        self.f.reports[csid2] = {'text': 'Result: delivery keeps failing.', 'at': self.clk(), 'open': False}
        self.poll_all()
        with subs.up_lock:
            subs.up_pending[0]['tries'] = subchats.UP_MAX_TRIES - 1
            subs.up_pending[0]['batch_until'] = 0
            subs._save_up()
        with mock.patch.object(subs, '_deliver_to_parent', return_value={'ok': False, 'error': 'boom'}):
            subs.deliver_up()
        self.assertEqual(len(subs.up_pending), 1)
        self.assertTrue(subs.up_pending[0].get('stalled'))
        self.assertNotIn(subs.up_pending[0]['eid'], subs.up_done)
        snap = self.app.sessions()
        p_row = next(r for r in snap['machines'][0]['sessions'] if r['sid'] == FROM)
        self.assertEqual(p_row['subs']['pending_up'], 1)
        self.assertTrue(p_row['pending_up'][0]['stalled'])

    def test_idle_terminal_parent_surfaces_pending_up_and_delivers_when_not_interactive(self):
        did, csid = self.spawn(name='Terminal parent child')
        self.f.chat(FROM).update(status='idle', kind='interactive')
        self.f.chat(csid).update(status='idle')
        self.f.reports[csid] = {'text': 'Result: ready for terminal parent.', 'at': self.clk(), 'open': False}
        self.poll_all()
        self.flush()
        self.assertEqual(sent_messages(self.f, FROM), [], 'never types into an open interactive terminal')
        snap = self.app.sessions()
        p_row = next(r for r in snap['machines'][0]['sessions'] if r['sid'] == FROM)
        self.assertEqual(p_row['subs']['pending_up'], 1)
        self.assertEqual(p_row['pending_up'][0]['reason'], 'terminal')
        self.assertIn('ready for terminal parent', p_row['pending_up'][0]['preview'])
        # Once parent is closed / no longer interactive, pending report delivers automatically
        self.f.chat(FROM).update(status='stopped', kind='background')
        self.clk.step(35)
        self.flush()
        msgs = sent_messages(self.f, FROM)
        self.assertEqual(len(msgs), 1)
        self.assertIn('ready for terminal parent', msgs[0][1])

    def test_stale_answered_question_dropped_and_repeated_identical_question_delivers(self):
        did, csid = self.spawn(name='Question lifecycle child')
        # Parent is busy; child asks question Q1
        self.f.chat(FROM).update(status='busy')
        self.f.chat(csid).update(status='idle')
        self.f.reports[csid] = {'text': 'Should I deploy now?', 'at': self.clk(), 'open': False}
        self.poll_all()
        self.assertTrue(any(x['kind'] == 'asked_report' for x in self.app.feat.subs.up_pending))
        # While parent is still busy, child resolves and finishes turn
        self.clk.step(5)
        self.f.reports[csid] = {'text': 'Result: deployed cleanly.', 'at': self.clk(), 'open': False}
        with self.app.feat.dispatch.lock:
            self.app.feat.dispatch.d[did].update(state='done', done_at=self.clk(), report='Result: deployed cleanly.')
            self.app.feat.dispatch._save()
        self.f.chat(FROM).update(status='idle')
        self.poll_all()
        self.flush()
        msgs = sent_messages(self.f, FROM)
        self.assertEqual(len(msgs), 1)
        self.assertIn('deployed cleanly', msgs[0][1])
        self.assertNotIn('Should I deploy now?', msgs[0][1], 'stale answered question must be dropped before dispatch')

        # Identical question asked a second time in the same turn gets a new ask_seq and delivers
        self.f.calls.clear()
        with self.app.feat.dispatch.lock:
            rec = self.app.feat.dispatch.d[did]
            rec['state'] = 'working'
            self.app.feat.dispatch._ask(rec, self.clk(), 'report', 'Should I deploy now?', self.clk())
            self.app.feat.dispatch._save()
            seq = rec.get('ask_seq')
        self.assertGreaterEqual(seq, 2)
        self.f.chat(FROM).update(status='idle')
        self.app.feat.subs.collect_up()
        self.flush()
        msgs = sent_messages(self.f, FROM)
        self.assertEqual(len(msgs), 1)
        self.assertIn('Should I deploy now?', msgs[0][1])

    def test_concurrent_up_job_done_does_not_detach_inflight_submission(self):
        did, csid = self.spawn(name='Race child')
        self.f.chat(FROM).update(status='idle')
        self.f.chat(csid).update(status='idle')
        self.f.reports[csid] = {'text': 'Result: concurrent race test.', 'at': self.clk(), 'open': False}
        self.poll_all()
        subs = self.app.feat.subs
        orig = subs._deliver_to_parent

        def racing_deliver(name, row, text, mid):
            # Simulate another job finishing and running _reconcile_up() BEFORE _deliver_to_parent returns!
            subs._reconcile_up()
            # mid must still be intact because mid is in _up_submitting
            self.assertEqual(subs.up_pending[0].get('mid'), mid)
            return orig(name, row, text, mid)

        self.clk.step(subchats.UP_BATCH_S + 1.0)
        with mock.patch.object(subs, '_deliver_to_parent', side_effect=racing_deliver):
            subs.deliver_up()
        self.flush()
        msgs = sent_messages(self.f, FROM)
        self.assertEqual(len(msgs), 1, 'concurrent reconciliation must not detach mid or duplicate delivery')
        self.assertIn('concurrent race test', msgs[0][1])


if __name__ == '__main__':
    unittest.main()
