"""Linked machines on the server side (nodes.py): RPCs through the hub, the fleet following the hub's paired list,
and POST /api/pair. A small fake hub stands in for sb-hub's /internal routes."""
import json, os, subprocess, sys, threading, unittest, urllib.error
from unittest import mock
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import mkdtemp
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'server'))
import fleet, nodes, server  # noqa: E402

MACH = [{'name': 'desk', 'label': 'Desk', 'target': 'me@x', 'os': 'mac'}]


class LostAnswer(unittest.TestCase):
    def test_child_exit_and_corrupt_reply_are_uncertain(self):
        for message in ('sb.py exited -1 with no answer', "sb.py's answer couldn't be read (bad JSON)", 'No such account'):
            answer = dict(ok=False, error=message)
            with mock.patch.object(nodes, 'hub_call', return_value=answer) as call:
                if message.startswith('sb.py'):
                    with self.assertRaises(fleet.MaybeDelivered):
                        nodes.transport(nodes.PREFIX + 'work', {'verb': 'start'}, 30)
                else:
                    self.assertEqual(nodes.transport(nodes.PREFIX + 'work', {'verb': 'start'}, 30), answer)
                self.assertEqual(call.call_count, 1)


class FakeHub:
    def __init__(self):
        self.nodes = [{'name': 'lab', 'label': 'Lab box', 'os': 'linux', 'online': True}]
        self.down, self.seen = set(), []
        hub = self

        class H(BaseHTTPRequestHandler):
            def log_message(self, *a):
                pass

            def _send(self, code, body):
                b = json.dumps(body).encode()
                self.send_response(code)
                self.send_header('Content-Type', 'application/json')
                self.send_header('Content-Length', str(len(b)))
                self.end_headers()
                self.wfile.write(b)

            def do_GET(self):
                hub.seen.append(('GET', self.path, None))
                if self.path == '/internal/nodes':
                    return self._send(200, {'ok': True, 'nodes': hub.nodes})
                self._send(404, {'ok': False, 'error': 'not found'})

            def do_POST(self):
                body = json.loads(self.rfile.read(int(self.headers.get('Content-Length') or 0)) or b'{}')
                hub.seen.append(('POST', self.path, body))
                if self.path == '/internal/pair':
                    return self._send(200, {'ok': True, 'code': 'K7M2QX', 'expires': 1234})
                if self.path.startswith('/internal/rpc/'):
                    name = self.path.split('/')[3].split('?')[0]
                    if name in hub.down:
                        return self._send(503, {'ok': False, 'error': "Lab box isn't linked to the hub right now."})
                    if body.get('verb') == 'list':
                        return self._send(200, {'ok': True, 'sessions': [{'sid': 's1', 'title': 'On the lab', 'mtime': 1.0}], 'replaced': []})
                    return self._send(200, {'ok': False, 'error': 'nope'})
                self._send(404, {'ok': False, 'error': 'not found'})

        self.httpd = ThreadingHTTPServer(('127.0.0.1', 0), H)
        self.url = f'http://127.0.0.1:{self.httpd.server_address[1]}'
        threading.Thread(target=self.httpd.serve_forever, daemon=True).start()

    def close(self):
        self.httpd.shutdown()
        self.httpd.server_close()


class NodesTest(unittest.TestCase):
    def setUp(self):
        self.hub = FakeHub()
        self.addCleanup(self.hub.close)
        self.ssh = []
        real_ssh, fleet.ssh_transport = fleet.ssh_transport, lambda t, r, to: self.ssh.append(t) or {'ok': True, 'sessions': []}
        self.addCleanup(setattr, fleet, 'ssh_transport', real_ssh)
        self.fleet = fleet.Fleet(MACH, lambda t, r, to: nodes.transport(t, r, to, hub=self.hub.url))

    def test_rpcs_go_through_the_hub_for_linked_machines_only(self):
        r = nodes.transport('node:lab', {'verb': 'list'}, 15, hub=self.hub.url)
        self.assertEqual(r['sessions'][0]['sid'], 's1')
        self.assertEqual(self.hub.seen[-1], ('POST', '/internal/rpc/lab?timeout=15', {'verb': 'list'}))
        nodes.transport('me@x', {'verb': 'list'}, 15, hub=self.hub.url)
        self.assertEqual(self.ssh, ['me@x'])
        self.hub.down.add('lab')
        with self.assertRaises(OSError) as e:
            nodes.transport('node:lab', {'verb': 'list'}, 15, hub=self.hub.url)
        self.assertEqual(str(e.exception), "Lab box isn't linked to the hub right now.")
        with self.assertRaises(OSError) as e:
            nodes.transport('node:lab', {'verb': 'list'}, 1, hub='http://127.0.0.1:9')
        self.assertIn('the hub is not reachable', str(e.exception))

    def test_the_fleet_follows_the_hub(self):
        self.assertTrue(nodes.sync(self.fleet, hub=self.hub.url))
        self.assertEqual(self.fleet.order, ['desk', 'lab'])
        self.assertEqual(self.fleet.machines['lab'], {'name': 'lab', 'label': 'Lab box', 'target': 'node:lab', 'os': 'linux'})
        self.assertFalse(nodes.sync(self.fleet, hub=self.hub.url), 'nothing new')

        self.fleet.poll()
        snap = {m['name']: m for m in self.fleet.snapshot()['machines']}
        self.assertTrue(snap['lab']['online'])
        self.assertEqual(snap['lab']['sessions'][0]['title'], 'On the lab')
        self.assertIsNone(snap['lab']['target'], 'targets never reach the page')
        self.hub.down.add('lab')
        self.fleet.poll()
        lab = next(m for m in self.fleet.snapshot()['machines'] if m['name'] == 'lab')
        self.assertFalse(lab['online'])
        self.assertIn("isn't linked", lab['error'])

        # the name the user gave a machine in Settings stays; an ssh machine's name is never taken over
        self.hub.nodes = [{'name': 'lab', 'label': 'Lab', 'os': 'linux'}, {'name': 'desk', 'label': 'Fake', 'os': 'linux'}]
        self.assertFalse(nodes.sync(self.fleet, hub=self.hub.url))
        self.assertEqual(self.fleet.machines['lab']['label'], 'Lab box')
        self.assertEqual(self.fleet.machines['desk']['target'], 'me@x')

        # the hub cannot be asked: nothing changes
        self.assertIsNone(nodes.sync(self.fleet, hub='http://127.0.0.1:9'))
        self.assertIn('lab', self.fleet.machines)

    def test_a_machine_the_hub_stops_listing_keeps_its_settings(self):
        # The hub answers with no machines when it lost its own file. Dropping them here threw away each one's name,
        # Claude folder and place in the list; linked again, they came back as new machines.
        nodes.sync(self.fleet, hub=self.hub.url)
        self.fleet.poll()
        self.fleet.rename('lab', 'The lab')
        self.fleet.set_root('lab', '~/Work')
        self.fleet.set_roam('lab', False)
        self.fleet.set_answers('lab', 'agy_answers', True)
        self.fleet.set_answers('lab', 'agy_free', True)
        self.fleet.reorder(['lab', 'desk'])
        told = []
        self.fleet.on_change = told.append
        self.hub.nodes = []
        self.assertFalse(nodes.sync(self.fleet, hub=self.hub.url))
        self.assertEqual(self.fleet.order, ['lab', 'desk'])
        lab = self.fleet.snapshot()['machines'][0]
        self.assertEqual((lab['name'], lab['label'], lab['online']), ('lab', 'The lab', False))
        self.assertIn('not linked to the hub any more', lab['error'])
        self.assertEqual(told, ['lab'], 'said once')
        nodes.sync(self.fleet, hub=self.hub.url)
        self.assertEqual(told, ['lab'], 'and not again at every poll')
        # the polls that follow do not swap what to do about it for the hub's "No linked machine is named lab."
        asked = len(self.hub.seen)
        self.fleet.poll()
        nodes.sync(self.fleet, hub=self.hub.url)
        self.assertIn('Link it again from Add a computer', self.fleet.snapshot()['machines'][0]['error'])
        self.assertEqual(told, ['lab'])
        self.assertEqual([p for _, p, _ in self.hub.seen[asked:] if 'rpc/lab' in p], [], 'nobody there to ask')

        # linked again: the same machine, as it was set up, and it shows at once
        self.hub.nodes = [{'name': 'lab', 'label': 'Lab box', 'os': 'linux', 'online': True, 'since': 7}]
        nodes.sync(self.fleet, hub=self.hub.url)
        m = self.fleet.machines['lab']
        self.assertEqual((m['label'], m.get('root'), m.get('roam')), ('The lab', '~/Work', False))
        self.assertNotIn('agy_free', m)
        self.assertNotIn('agy_answers', m, 'it may be another computer: a person turns it on again')
        self.assertTrue(self.fleet.snapshot()['machines'][0]['online'])

    def test_relinking_another_computer_under_same_name_resets_roam_and_answers(self):
        # First pairing: turn on roam and agy_answers (#706)
        self.hub.nodes = [{'name': 'lab', 'label': 'Lab', 'os': 'linux', 'online': True, 'since': 1, 'paired': 1700000000}]
        nodes.sync(self.fleet, hub=self.hub.url)
        self.fleet.set_roam('lab', True)
        self.fleet.set_answers('lab', 'agy_answers', True)
        self.assertEqual(self.fleet.machines['lab']['paired'], 1700000000)

        # Ordinary restart / reconnect of the SAME computer (same `paired`): choices stay on
        self.hub.nodes = [{'name': 'lab', 'label': 'Lab', 'os': 'linux', 'online': True, 'since': 2, 'paired': 1700000000}]
        nodes.sync(self.fleet, hub=self.hub.url)
        self.assertIs(self.fleet.machines['lab'].get('roam'), True)
        self.assertIs(self.fleet.machines['lab'].get('agy_answers'), True)

        # Another computer linked under the same name while the server missed the unlink (`paired` changed):
        # both roam and agy_answers reset to their safe off values
        self.hub.nodes = [{'name': 'lab', 'label': 'Lab', 'os': 'linux', 'online': True, 'since': 3, 'paired': 1700009999}]
        nodes.sync(self.fleet, hub=self.hub.url)
        m = self.fleet.machines['lab']
        self.assertIs(m.get('roam'), False)
        self.assertNotIn('agy_answers', m)
        self.assertEqual(m.get('paired'), 1700009999)

    def test_partial_list_cannot_unlink_a_computer(self):
        self.hub.nodes = [{'name': 'lab'}]
        nodes.sync(self.fleet, hub=self.hub.url)
        for rows in ([None], [{'name': 'Not A Name!'}]):
            self.hub.nodes = rows
            nodes.sync(self.fleet, hub=self.hub.url)
            self.assertNotIn('lab', self.fleet.unlinked)
        with mock.patch.object(nodes, 'hub_call', return_value={'ok': False, 'nodes': []}):
            self.assertIsNone(nodes.sync(self.fleet))
        self.assertNotIn('lab', self.fleet.unlinked)

    def test_late_hub_list_cannot_undo_a_new_pairing(self):
        def old_list(*args, **kwargs):
            with mock.patch.object(nodes, 'hub_call', return_value={'nodes': [{'name': 'lab'}]}):
                nodes.sync(self.fleet)
            self.fleet.set_roam('lab', True)
            return {'nodes': []}

        with mock.patch.object(nodes, 'hub_call', side_effect=old_list):
            nodes.sync(self.fleet)
        self.assertNotIn('lab', self.fleet.unlinked)
        self.assertTrue(self.fleet.machines['lab']['roam'])

    def test_incomplete_roster_does_not_refresh_a_missing_link(self):
        nodes.sync(self.fleet, hub=self.hub.url, poll_new=False)
        self.assertTrue(self.fleet._linked('lab'))
        self.fleet.links_at -= fleet.LINK_FRESH + 1
        for rows in ([None], [{'name': 'lab'}]):
            with mock.patch.object(nodes, 'hub_call', return_value={'nodes': rows}):
                nodes.sync(self.fleet)
            self.assertFalse(self.fleet._linked('lab'))
        self.assertNotIn('lab', self.fleet.unlinked)

    def test_first_poll_cannot_restore_a_dropped_link(self):
        self.hub.nodes[0]['since'] = 7
        self.check_dropped_link()

    def test_link_without_a_timestamp_also_retires_a_late_poll(self):
        self.hub.nodes[0].pop('since', None)
        self.check_dropped_link()

    def check_dropped_link(self):
        nodes.sync(self.fleet, hub=self.hub.url, poll_new=False)

        def late(*args):
            self.hub.nodes[0]['online'] = False
            nodes.sync(self.fleet, hub=self.hub.url)
            return {'ok': True, 'sessions': []}

        self.fleet.transport = late
        self.fleet.poll_one('lab')
        self.assertIs(self.fleet.state['lab']['online'], False)
        self.assertNotIn('lab', self.fleet.node_links)
        self.assertIn('lab', self.fleet.node_offline)
        with mock.patch.object(nodes, 'hub_call', side_effect=OSError('hub unavailable')):
            self.assertIsNone(nodes.sync(self.fleet))
        self.assertNotIn('lab', self.fleet.node_offline)

    def test_a_new_link_retires_an_old_answer_without_an_offline_poll(self):
        self.hub.nodes[0]['since'] = 7
        nodes.sync(self.fleet, hub=self.hub.url, poll_new=False)
        def late(*args):
            self.hub.nodes[0]['since'] = 9
            nodes.sync(self.fleet, hub=self.hub.url, poll_new=False)
            return {'ok': True, 'sessions': [{'sid': 'old'}]}
        self.fleet.transport = late
        self.fleet.poll_one('lab')
        self.assertEqual(self.fleet.state['lab']['sessions'], [])

    def test_slow_first_answer_after_reconnect_is_unknown(self):
        nodes.sync(self.fleet, hub=self.hub.url, poll_new=False)
        self.fleet.store('lab', {'online': False})
        self.fleet.transport = mock.Mock(side_effect=fleet.MaybeDelivered('timeout'))
        self.fleet.poll_one('lab')
        self.assertIsNone(self.fleet.state['lab']['online'])
        self.assertTrue(self.fleet.state['lab']['slow'])

    def test_bad_list_and_hub_restart_keep_the_last_board(self):
        self.hub.nodes[0]['online'] = True
        nodes.sync(self.fleet, hub=self.hub.url, poll_new=False)
        self.fleet.poll_one('lab')
        before = self.fleet.state['lab']['sessions']
        self.assertTrue(before)
        for answer in ({'ok': True}, {'ok': True, 'sessions': [None]}, OSError('hub restarting')):
            self.fleet.transport = mock.Mock(side_effect=[answer])
            self.fleet.poll_one('lab')
            self.assertTrue(self.fleet.state['lab']['online'])
            self.assertEqual(self.fleet.state['lab']['sessions'], before)
        self.fleet.transport = mock.Mock(side_effect=OSError('hub restarting'))
        with self.assertRaises(fleet.FleetError):
            self.fleet.call('lab', {'verb': 'list'})
        self.assertTrue(self.fleet.state['lab']['online'])
        self.fleet.node_links.clear()
        self.hub.nodes[0]['online'] = False
        nodes.sync(self.fleet, hub=self.hub.url)
        self.assertIs(self.fleet.state['lab']['online'], False)

    def test_new_link_poll_does_not_lock_the_roster(self):
        self.hub.nodes[0]['since'] = 9
        held = []
        def read(*args):
            held.append(nodes._sync_lock.locked())
            return dict(ok=True, sessions=[])
        self.fleet.transport = read
        nodes.sync(self.fleet, hub=self.hub.url)
        self.assertEqual(held, [False])
        prior = self.fleet.state['lab']
        self.hub.nodes[0]['online'] = False
        nodes.sync(self.fleet, hub=self.hub.url)
        self.fleet.poll_one('lab', expected=prior)
        self.assertEqual(held, [False])
        self.assertFalse(self.fleet.state['lab']['online'])

    def test_mixed_rows_update_and_request_a_full_list(self):
        nodes.sync(self.fleet, hub=self.hub.url, poll_new=False)
        self.fleet.transport = mock.Mock(side_effect=[
            dict(ok=True, sessions=[dict(sid='a'), dict(sid='b')], features=['list_changes']),
            dict(ok=True, sessions=[None, dict(sid='a', title='Updated')], features=['list_changes']),
            dict(ok=True, sessions=[dict(sid='a')])])
        self.fleet.poll_one('lab')
        self.fleet.poll_one('lab')
        row = self.fleet.state['lab']
        self.assertEqual([x['sid'] for x in row['sessions']], ['a', 'b'])
        self.assertEqual(row['sessions'][0]['title'], 'Updated')
        self.assertTrue(row['slow'])
        self.fleet.poll_one('lab')
        self.assertNotIn('known_sessions', self.fleet.transport.call_args.args[1])
        self.assertFalse(row['slow'])
        self.assertEqual(len(row['sessions']), 1)

    def test_first_poll_ignores_unreadable_ids(self):
        nodes.sync(self.fleet, hub=self.hub.url, poll_new=False)
        self.fleet.transport = mock.Mock(return_value=dict(ok=True, sessions=[dict(sid=[]), dict(sid='a')]))
        self.fleet.poll_one('lab')
        self.assertEqual([x['sid'] for x in self.fleet.state['lab']['sessions']], ['a'])

    def test_one_bad_row_does_not_spend_another_chats_grace(self):
        nodes.sync(self.fleet, hub=self.hub.url, poll_new=False)
        def poll(*rows):
            self.fleet.transport = mock.Mock(return_value=dict(ok=True, sessions=list(rows)))
            self.fleet.poll_one('lab')
        poll(dict(sid='a'), dict(sid='b'), dict(sid='c'))
        for _ in range(fleet.ODD_LISTS):
            poll(None, dict(sid='a'), dict(sid='c'))
        poll(None, dict(sid='c'))
        self.assertEqual({x['sid'] for x in self.fleet.state['lab']['sessions']}, {'a', 'c'})

    def test_a_row_that_stays_odd_does_not_keep_closed_chats(self):
        nodes.sync(self.fleet, hub=self.hub.url, poll_new=False)
        self.fleet.transport = mock.Mock(return_value=dict(ok=True, sessions=[dict(sid='a'), dict(sid='b')]))
        self.fleet.poll_one('lab')
        self.fleet.transport = mock.Mock(return_value=dict(ok=True, sessions=[None, dict(sid='a')]))
        for _ in range(fleet.ODD_LISTS):
            self.fleet.poll_one('lab')
            self.assertEqual(len(self.fleet.state['lab']['sessions']), 2)
        self.fleet.poll_one('lab')
        row = self.fleet.state['lab']
        self.assertEqual([x['sid'] for x in row['sessions']], ['a'])
        self.assertFalse(row['slow'])
        self.assertTrue(row['online'])

    def test_explicit_offline_clears_unknown_slow_even_without_seen_link(self):
        nodes.sync(self.fleet, hub=self.hub.url, poll_new=False)
        self.fleet.node_links.clear()
        self.fleet.store('lab', dict(online=None, slow=True))
        self.hub.nodes[0]['online'] = False
        nodes.sync(self.fleet, hub=self.hub.url)
        self.assertIs(self.fleet.state['lab']['online'], False)
        self.assertFalse(self.fleet.state['lab']['slow'])

    def test_regular_poll_asks_new_links_only_once(self):
        self.hub.nodes[0]['since'] = 7
        self.assertTrue(nodes.sync(self.fleet, hub=self.hub.url, poll_new=False))
        self.assertEqual(self.fleet.node_links.get('lab'), 7)
        nodes.sync(self.fleet, hub=self.hub.url)
        self.fleet.poll()
        self.assertTrue(self.fleet.state['lab']['online'])
        self.assertEqual(sum('rpc/lab' in path for _, path, _ in self.hub.seen), 1)

    def test_only_explicit_busy_refusals_are_retried(self):
        with mock.patch.object(nodes, 'hub_call', side_effect=[{'ok': True, 'node_busy': True}, {}]) as call:
            self.assertTrue(nodes.transport('node:lab', {'verb': 'start'}, 40, sleep=lambda _: None)['ok'])
            call.assert_called_once()
            with self.assertRaises(fleet.MaybeDelivered):
                nodes.transport('node:lab', {'verb': 'start'}, 40)

    def test_one_odd_machine_or_answer_never_stops_the_sync(self):
        self.hub.nodes = [{'name': 'Not A Name!', 'label': 7, 'os': None}, None, {'name': 5}, {'name': 'lab', 'label': ['x'], 'os': 'linux'}]
        self.assertTrue(nodes.sync(self.fleet, hub=self.hub.url))
        self.assertEqual(self.fleet.order, ['desk', 'lab'])
        self.assertEqual(self.fleet.machines['lab']['label'], 'lab')
        for odd in ('x', None, {'a': 1}):
            self.hub.nodes = odd
            self.assertIsNone(nodes.sync(self.fleet, hub=self.hub.url), 'an answer that is no list changes nothing')
        self.assertEqual(self.fleet.order, ['desk', 'lab'])

    def test_a_call_that_may_have_arrived_is_told_apart_from_one_that_never_left(self):
        said = {}
        hub = self.hub

        class Odd(hub.httpd.RequestHandlerClass):
            def do_POST(self):
                self.rfile.read(int(self.headers.get('Content-Length') or 0))
                self._send(*said['now'])
        hub.httpd.RequestHandlerClass = Odd
        ask = lambda: nodes.transport('node:lab', {'verb': 'start'}, 5, hub=hub.url)
        for code, msg, maybe in ((504, "Lab isn't linked to the hub right now. Connection dropped.", True),
                                 (504, 'Lab box did not answer in 40 s.', True),
                                 (503, 'The link to Lab box dropped before it answered.', True),
                                 (503, "Lab box isn't linked to the hub right now.", False),
                                 (503, "Can't tell which computers are linked to the hub right now. Nothing was sent.", False),
                                 (503, "Your home computer can't read its list of linked computers right now.", False),
                                 (404, 'No linked computer is named lab.', False)):
            said['now'] = (code, {'ok': False, 'error': msg})
            with self.assertRaises(OSError) as e:
                ask()
            self.assertEqual(isinstance(e.exception, fleet.MaybeDelivered), maybe, msg)
            self.assertEqual(str(e.exception), msg)
        with self.assertRaises(OSError) as e:
            nodes.transport('node:lab', {'verb': 'start'}, 1, hub='http://127.0.0.1:9')
        self.assertNotIsInstance(e.exception, fleet.MaybeDelivered, 'nothing listens there: it never left')
        for boom in (BrokenPipeError(32, 'Broken pipe'), ConnectionResetError(54, 'reset')):  # it broke off on the way
            with mock.patch.object(nodes, 'direct_open', mock.Mock(side_effect=urllib.error.URLError(boom))), \
                    self.assertRaises(fleet.MaybeDelivered):
                nodes.transport('node:lab', {'verb': 'start'}, 5, hub=hub.url)

    def test_an_answer_cut_off_part_way_is_an_oserror_like_any_other(self):
        import http.client, socket
        for boom in (http.client.IncompleteRead(b'{"ok"'), http.client.BadStatusLine(''), socket.timeout('timed out'), RecursionError()):
            def cut(req, timeout=None, boom=boom):
                raise boom
            with mock.patch.object(nodes, 'direct_open', cut):
                with self.assertRaises(fleet.MaybeDelivered):  # it went out: never sent again by itself
                    nodes.transport('node:lab', {'verb': 'start'}, 5, hub=self.hub.url)
                self.assertIsNone(nodes.sync(fleet.Fleet([], lambda *a: {'ok': True}), hub=self.hub.url), 'the poller goes on')
                with self.assertRaises(OSError) as e:
                    nodes.control_call('GET', '/status', control='http://127.0.0.1:9')
                self.assertIn('could not be read' if isinstance(boom, RecursionError) else 'did not answer', str(e.exception))

    def busy(self, times):
        """The machine turns this many requests away; returns what was sent and the waits in between."""
        sent, slept, now = [], [], [0.0]

        def call(method, path, body=None, timeout=10, hub=None):
            sent.append(path)
            return {'ok': False, 'node_busy': True, 'error': 'busy'} if len(sent) <= times else {'ok': True, 'sessions': []}

        def sleep(s):
            slept.append(s)
            now[0] += s
        p = mock.patch.object(nodes, 'hub_call', call)
        p.start()
        self.addCleanup(p.stop)
        return sent, slept, lambda t, r, to: nodes.transport(t, r, to, sleep=sleep, clock=lambda: now[0])

    def test_a_request_a_busy_machine_turned_away_is_sent_again(self):
        sent, slept, go = self.busy(3)
        self.assertTrue(go('node:lab', {'verb': 'start'}, 40)['ok'])
        self.assertEqual((len(sent), slept), (4, [0.5, 1, 2]))
        self.assertTrue(sent[-1].endswith('timeout=36'), 'all tries share the one time limit')

    def test_a_request_never_starts_with_little_of_its_time_left(self):
        # The machine as sb-node lanes.rs has it: a request waits up to 5 s or half its time for its turn, and then
        # runs with what is left. With the line full it is turned away at once.
        for limit in (4, 15, 40, 90):
            for full in (False, True):
                for turn in (x / 4 for x in range(limit * 4 + 1)):
                    now, had = [0.0], []

                    def call(method, path, body=None, timeout=10, hub=None):
                        left = int(path.rsplit('=', 1)[1])
                        wait = 0 if full else min(5, left / 2)
                        if turn > now[0] + wait:
                            now[0] += wait
                            return {'ok': False, 'node_busy': True}
                        had.append(left - max(0, turn - now[0]))
                        return {'ok': True}

                    def sleep(s):
                        now[0] += s
                    with mock.patch.object(nodes, 'hub_call', call):
                        try:
                            nodes.transport('node:lab', {'verb': 'start'}, limit, sleep=sleep, clock=lambda: now[0])
                        except fleet.Busy:
                            self.assertEqual(had, [])
                    self.assertTrue(all(h >= limit / 2 for h in had), (limit, full, turn, had))

    def test_a_busy_answer_starts_the_count_of_slow_polls_over(self):
        nodes.sync(self.fleet, hub=self.hub.url)
        self.fleet.poll()

        def failing(e):
            def go(t, r, to):
                raise e
            return go
        for _ in range(3):
            self.fleet.transport = failing(fleet.MaybeDelivered('timed out'))
            for _ in range(fleet.SLOW_POLLS - 1):
                self.fleet.poll_one('lab')
            self.fleet.transport = failing(fleet.Busy('it has too many requests to answer'))
            self.fleet.poll_one('lab')
            self.assertTrue(self.fleet.state['lab']['online'])

    def test_a_linked_machine_that_answers_late_is_slow_not_offline(self):
        # 2026-12-27: a laptop under heavy load, its link up the whole time, was offline on the board for minutes
        self.hub.nodes = [{'name': 'lab', 'label': 'Lab', 'os': 'linux', 'online': True, 'since': 1}]
        nodes.sync(self.fleet, hub=self.hub.url)
        self.fleet.poll()
        answer = self.fleet.transport
        now = lambda: next(m for m in self.fleet.snapshot()['machines'] if m['name'] == 'lab')

        def late(t, r, to):
            raise fleet.MaybeDelivered('timed out')
        self.fleet.transport = late
        for n in range(1, fleet.SLOW_POLLS + 3):
            self.fleet.poll_one('lab')
            self.assertEqual((now()['online'], bool(now().get('slow'))), (True, n >= fleet.SLOW_POLLS))
        self.fleet.transport = answer
        self.fleet.poll_one('lab')
        self.assertEqual((now()['online'], now()['slow']), (True, False))
        self.fleet.transport = late
        for _ in range(fleet.SLOW_POLLS):
            self.fleet.poll_one('lab')
        self.hub.nodes[0]['online'] = False  # the link itself drops: offline at once
        nodes.sync(self.fleet, hub=self.hub.url)
        self.assertEqual((now()['online'], now()['slow']), (False, False))

    def test_an_old_word_on_the_link_does_not_keep_it_online(self):
        self.hub.nodes = [{'name': 'lab', 'label': 'Lab', 'os': 'linux', 'online': True, 'since': 1}]
        nodes.sync(self.fleet, hub=self.hub.url)
        self.fleet.poll()

        def late(t, r, to):
            raise fleet.MaybeDelivered('the hub did not answer')
        self.fleet.transport = late
        self.fleet.links_at -= fleet.LINK_FRESH + 1  # the hub itself stopped answering
        for _ in range(fleet.SLOW_POLLS):
            self.fleet.poll_one('lab')
        self.assertFalse(self.fleet.state['lab']['online'])

    def test_a_machine_that_stays_busy_is_not_offline(self):
        nodes.sync(self.fleet, hub=self.hub.url)
        self.fleet.poll()
        said = lambda: next(m for m in self.fleet.snapshot()['machines'] if m['name'] == 'lab')
        before = said()['sessions']
        self.assertTrue(said()['online'] and before)
        _, slept, self.fleet.transport = self.busy(10 ** 6)
        for _ in range(fleet.SLOW_POLLS + 1):
            self.fleet.poll_one('lab')
        with self.assertRaises(fleet.FleetError) as e:
            self.fleet.call('lab', {'verb': 'start'}, 40)
        self.assertIn('is busy right now', str(e.exception))
        self.assertNotIn('not reachable', str(e.exception))
        self.assertFalse(e.exception.maybe_delivered, 'nothing was started: it is safe to try again')
        self.assertTrue(said()['online'])
        self.assertEqual([s['sid'] for s in said()['sessions']], [s['sid'] for s in before])
        self.assertLess(sum(slept), 15 * (fleet.SLOW_POLLS + 1) + 40)

    def test_an_empty_fleet_polls(self):
        f = fleet.Fleet([], lambda t, r, to: nodes.transport(t, r, to, hub=self.hub.url))
        f.poll()
        nodes.sync(f, hub=self.hub.url)
        f.poll()
        self.assertTrue(f.snapshot()['machines'][0]['online'])

    def test_removing_a_machine_the_hub_forgot(self):
        # Audit, server 5: unlinked at the hub, it stays in the list until it is removed; the hub's "no such machine"
        # must not stand in the way of that.
        nodes.sync(self.fleet, hub=self.hub.url)
        app = server.App(self.fleet, state_dir=Path(mkdtemp()), web_dir=Path(mkdtemp()))
        old = nodes.HUB
        self.addCleanup(setattr, nodes, 'HUB', old)
        nodes.HUB = 'http://127.0.0.1:9'
        with self.assertRaises(server.HttpError) as e:
            app.post('/api/machines', {'op': 'remove', 'machine': 'lab'})
        self.assertEqual(e.exception.code, 502)
        self.assertIn('lab', self.fleet.machines, 'the hub would bring it back: it stays')
        nodes.HUB, said = self.hub.url, []
        real = nodes.hub_call

        def forgot(method, path, body=None, **kw):
            said.append(path)
            raise OSError('No linked machine is named lab.')
        nodes.hub_call = forgot
        self.addCleanup(setattr, nodes, 'hub_call', real)
        self.assertTrue(app.post('/api/machines', {'op': 'remove', 'machine': 'lab'})['ok'])
        self.assertEqual(said, ['/internal/unpair/lab'])
        self.assertNotIn('lab', self.fleet.machines)

    def test_add_a_machine(self):
        state = Path(mkdtemp())
        app = server.App(self.fleet, state_dir=state, web_dir=Path(__file__).resolve().parents[1] / 'server' / 'web', guard_delay=0.05)
        old, nodes.HUB = nodes.HUB, self.hub.url
        self.addCleanup(setattr, nodes, 'HUB', old)
        app.cfg_dir.mkdir(parents=True, exist_ok=True)
        (app.cfg_dir / 'downloads.json').write_text('{"url": "http://100.64.0.5:8131/app"}')  # what publish.sh writes
        r = app.post('/api/pair', {}, host='100.64.0.5:8130')
        self.assertEqual(r['code'], 'K7M2QX')
        self.assertEqual(r['hub'], '100.64.0.5:8132')
        self.assertEqual(r['pair'], 'switchboard-node pair 100.64.0.5:8132 K7M2QX')
        mac, win = r['install']['mac'], r['install']['windows']
        self.assertTrue(mac.startswith('n=$(mktemp) && curl -fsSL http://100.64.0.5:8131/node/switchboard-node-mac -o "$n"'))
        self.assertIn('"$n" pair 100.64.0.5:8132 K7M2QX && "$n" install', mac)
        self.assertIn('test -f ~/.claude/switchboard/sb.py ||', mac)  # an agent already there is never replaced
        self.assertIn('switchboard-node-linux', r['install']['linux'])
        self.assertIn('iwr -UseBasicParsing http://100.64.0.5:8131/node/switchboard-node.exe', win)
        self.assertIn('if (-not (Test-Path $s))', win)
        # this server's own downloads, with its install script beside them: the line runs that script, which
        # also brings Switchboard's own Python to a computer that has none
        kit = Path(mkdtemp()) / 'downloads'
        (kit / 'node').mkdir(parents=True)
        for f in nodes.KIT_FILES:
            (kit / 'node' / f).write_text('x')
        (app.cfg_dir / 'downloads.json').unlink()
        r = nodes.pair('100.64.0.5:8130', hub=self.hub.url, cfg_dir=app.cfg_dir, kit_node=kit / 'node')
        self.assertIn('n=$(mktemp)', r['install']['mac'], 'no install script there: the node is fetched by itself')
        for f in ('install-agent.sh', 'install-agent.ps1'):
            (kit / f).write_text('x')
        r = nodes.pair('100.64.0.5:8130', hub=self.hub.url, cfg_dir=app.cfg_dir, kit_node=kit / 'node')
        line = f'curl -fsSL http://100.64.0.5:8131/install-agent.sh | bash -s -- --server 100.64.0.5 --code {r["code"]}'
        self.assertEqual((r['install']['mac'], r['install']['linux']), (line, line))
        self.assertEqual(r['install']['windows'], '& ([scriptblock]::Create((iwr -UseBasicParsing http://100.64.0.5:8131/install-agent.ps1)'
                                                  f'.Content)) -Server 100.64.0.5 -Code {r["code"]}')
        self.assertEqual(r['pair'], f'switchboard-node pair 100.64.0.5:8132 {r["code"]}')
        nodes.HUB = 'http://127.0.0.1:9'
        with self.assertRaises(server.HttpError) as e:
            app.post('/api/pair', {}, host='10.0.0.5:8130')
        self.assertEqual(e.exception.code, 502)
        self.assertIn("Your home computer couldn't create a pairing code", str(e.exception))


class AgentNameTest(unittest.TestCase):
    """sb.py names its machine the way the node paired it, so hook events reach the right machine."""

    def test_the_paired_name_wins(self):
        import os
        from tests.helpers import fresh_sb
        tmp = Path(mkdtemp())
        old = os.environ.get('HOME')
        os.environ['HOME'] = str(tmp)
        self.addCleanup(lambda: os.environ.__setitem__('HOME', old) if old else os.environ.pop('HOME', None))
        sb = fresh_sb(tmp)
        default = sb.machine_name()
        self.assertRegex(default, r'^[a-z0-9]{1,32}$')  # this computer's own name until the server says otherwise
        sb.remember_identity({'verb': 'list', 'as': 'studio'})
        self.assertEqual(sb.machine_name(), 'studio', 'the name the server polls it as')
        default = 'studio'
        cfg = tmp / '.config' / 'switchboard'
        cfg.mkdir(parents=True)
        (cfg / 'node.json').write_text(json.dumps({'hub': 'h:8132', 'machine': 'lab', 'token': 'x'}))
        self.assertEqual(sb.machine_name(), 'lab')
        (cfg / 'node.json').write_text(json.dumps({'machine': '../Bad'}))
        self.assertEqual(sb.machine_name(), default)
        (cfg / 'node.json').write_text('{nope')
        self.assertEqual(sb.machine_name(), default)


class ControlProxyTest(unittest.TestCase):
    """GET and POST /api/keys/devices and POST /api/pair_device: a thin proxy to the node's control API on this computer
    (plan section 3.5). The node has no control API yet, so a stand-in answers with the plan's shapes."""

    def setUp(self):
        from tests.test_keys import FakeControl
        self.control = FakeControl()
        self.addCleanup(self.control.close)
        old = nodes.CONTROL
        nodes.CONTROL = self.control.url
        self.addCleanup(setattr, nodes, 'CONTROL', old)
        self.app = server.App(fleet.Fleet(MACH, lambda *a: {'ok': True, 'sessions': []}), state_dir=Path(mkdtemp()),
                              web_dir=Path(__file__).resolve().parents[1] / 'server' / 'web')

    def test_the_paired_devices_with_the_fields_an_app_needs_and_no_other(self):
        r = self.app.get('/api/keys/devices')
        self.assertTrue(r['ok'])
        self.assertEqual([d['machine'] for d in r['devices']], ['lab', 'tower'])
        self.assertEqual(sorted(r['devices'][1]), ['id', 'kind', 'last_seen', 'machine', 'name', 'paired', 'path', 'via'])
        method, path, body, headers = self.control.seen[-1]
        self.assertEqual((method, path, body), ('GET', '/devices', None))
        self.assertNotIn('origin', headers)
        self.assertTrue(headers['host'].startswith('127.0.0.1:'))

    def test_a_code_and_a_link_for_one_more_device(self):
        r = self.app.post('/api/pair_device', {'anything': 'is ignored'})
        self.assertEqual(r, {'ok': True, 'code': 'ABCD-EFGH', 'link': 'switchboard://pair/1?h=x&s=y', 'expires': 1234})
        method, path, body, headers = self.control.seen[-1]
        self.assertEqual((method, path, body), ('POST', '/pair/new', {}))
        self.assertIn('application/json', headers['content-type'])
        self.assertNotIn('origin', headers)

    def test_no_code_while_the_helper_here_looks_at_the_wrong_ports(self):
        at = mock.Mock(return_value=(8140, 8131, 8132))
        with mock.patch.multiple(nodes.ports_mod, read=at, kept=at):
            self.control.role = 'home'
            with self.assertRaises(server.HttpError) as e:
                self.app.post('/api/pair_device', {})
            self.assertEqual(e.exception.code, 409)
            self.assertTrue(str(e.exception).startswith('switchboard-node on this home computer is an older version.'))
            self.assertNotIn('/pair/new', [s[1] for s in self.control.seen])
            why = [b['text'] for b in self.app.get('/api/keys/readiness')['blockers'] if b['kind'] == 'node']
            self.assertEqual(len(why), 1)
            self.assertIn('8140 and 8132', why[0])
            self.control.leads_to = '127.0.0.1:8140'
            self.assertTrue(self.app.post('/api/pair_device', {})['ok'])

    def test_remove_a_device(self):
        gone = self.control.devices[1]['id']
        self.assertEqual(self.app.post('/api/keys/devices', {'remove': gone}), {'ok': True})
        self.assertEqual(self.control.seen[-1][:3], ('POST', '/devices/remove', {'id': gone}))
        self.assertEqual(len(self.app.get('/api/keys/devices')['devices']), 1)
        with self.assertRaises(server.HttpError) as e:
            self.app.post('/api/keys/devices', {'remove': gone})
        self.assertEqual(e.exception.code, 502)
        self.assertIn('No paired device has that id.', str(e.exception), "the node's own words")
        asked = len(self.control.seen)
        for bad in (None, '', 5, 'x', '../status', 'a b c d e f g h', ['id-tower-0001'], 'x' * 200):
            with self.assertRaises(server.HttpError) as e:
                self.app.post('/api/keys/devices', {'remove': bad})
            self.assertEqual(e.exception.code, 400, bad)
        self.assertEqual(len(self.control.seen), asked, 'nothing was sent on')

    def test_removing_a_computers_device_removes_the_computer_from_the_list(self):
        f, hub = self.app.fleet, []
        f.add_machine({'name': 'lab', 'label': 'Lab', 'target': 'node:lab', 'os': 'linux'}, by_user=False)
        f.add_machine({'name': 'studio', 'label': 'Studio', 'target': 'node:studio', 'os': 'mac'}, by_user=False)
        f.add_machine({'name': 'tower', 'label': 'Tower', 'target': 'me@y', 'os': 'windows'})
        self.control.devices.append(dict(self.control.devices[0], id='id-studio-0001', machine='studio'))
        self.control.devices.append(dict(self.control.devices[0], id='id-phone-00001', kind='phone', machine='lab'))
        before = [n for n in f.order if n not in ('lab', 'studio')]
        with mock.patch.object(nodes, 'hub_call', lambda method, path, body=None, **kw: hub.append((method, path)) or {'ok': True}):
            # a phone paired under a computer's name is only a phone
            self.assertEqual(self.app.post('/api/keys/devices', {'remove': 'id-phone-00001'}), {'ok': True})
            self.assertIn('lab', f.order)
            # this home computer's own entry stays
            self.assertEqual(self.app.post('/api/keys/devices', {'remove': 'id-studio-0001'}), {'ok': True})
            self.assertIn('studio', f.order)
            # a computer reached over ssh keeps its row
            self.assertEqual(self.app.post('/api/keys/devices', {'remove': 'id-tower-0001'}), {'ok': True})
            self.assertIn('tower', f.order)
            self.assertEqual(hub, [])
            self.assertEqual(self.app.post('/api/keys/devices', {'remove': 'id-lab-0001'}), {'ok': True})
        self.assertEqual(hub, [('POST', '/internal/unpair/lab')])
        self.assertEqual([n for n in f.order if n != 'studio'], before, 'the computer left the list with its device')

    def test_a_hub_that_does_not_answer_does_not_keep_the_row(self):
        f = self.app.fleet
        f.add_machine({'name': 'lab', 'label': 'Lab', 'target': 'node:lab', 'os': 'linux'}, by_user=False)

        def down(*a, **kw):
            raise OSError('the hub is not reachable')
        with mock.patch.object(nodes, 'hub_call', down):
            self.assertEqual(self.app.post('/api/keys/devices', {'remove': 'id-lab-0001'}), {'ok': True})
        self.assertNotIn('lab', f.order)

    def test_a_removal_the_hub_has_not_heard_of_is_passed_on(self):
        real = nodes.control_call

        def half_done(method, path, *a, **kw):
            v = real(method, path, *a, **kw)
            return dict(v, waiting=True) if path == '/devices/remove' else dict(v, removing=['Lab', 5, ''])
        with mock.patch.object(nodes, 'control_call', half_done):
            self.assertEqual(self.app.post('/api/keys/devices', {'remove': 'id-tower-0001'}), {'ok': True, 'waiting': True})
            self.assertEqual(self.app.get('/api/keys/devices')['removing'], ['Lab'])
        self.assertNotIn('removing', self.app.get('/api/keys/devices'))

    def test_a_list_nobody_checked_since_a_restore_says_so(self):
        real = nodes.control_call
        for said, passed in ((True, True), (False, None), ('yes', None), (None, None)):
            with mock.patch.object(nodes, 'control_call', lambda *a, **kw: dict(real(*a, **kw), check=said)):
                self.assertEqual(self.app.get('/api/keys/devices').get('check'), passed)

    def test_another_home_claim_is_shown_and_settled_with_stay(self):
        real = nodes.control_call
        stayed = []

        def fake(method, path, *a, **kw):
            if path == '/devices':
                return dict(real(method, path, *a, **kw), claimed={'pair': 'current', 'restored': 1700000000, 'line': 'Another computer was made home and cannot be reached.'})
            if path == '/home/stay-checked':
                self.assertEqual(a[0], {'pair': 'current'})
                return {'ok': True, 'epoch': 6}
            if path == '/home/stay':
                stayed.append(1)
                return {'ok': True, 'epoch': 5}
            return real(method, path, *a, **kw)
        with mock.patch.object(nodes, 'control_call', fake):
            with mock.patch.object(nodes, 'own_machine', return_value='personal'):
                got = self.app.get('/api/keys/devices')
            self.assertEqual(got['claimed']['line'], 'Connected to personal. Another computer was made home and cannot be reached.')
            pair = got['claimed']['pair']
            self.assertEqual(self.app.post('/api/keys/devices', {'stay_for': pair})['epoch'], 6)
            for invalid in (None, '', True, 'x' * 513):
                with self.assertRaises(server.HttpError):
                    self.app.post('/api/keys/devices', {'stay_for': invalid})
            res = self.app.post('/api/keys/devices', {'stay': True})
            self.assertEqual(res, {'ok': True, 'epoch': 5})
        self.assertEqual(len(stayed), 1)
        with mock.patch.object(nodes, 'control_call', return_value={}) as call, self.assertRaises(server.HttpError) as err:
            self.app.post('/api/keys/devices', {'stay_for': 'old'})
        self.assertEqual(err.exception.code, 409)
        call.assert_called_once_with('POST', '/home/stay-checked', {'pair': 'old'}, timeout=30, control=None)
        with mock.patch.object(nodes, 'control_call', side_effect=nodes.Refused('The home computers changed.')) as call, \
                self.assertRaises(server.HttpError) as err:
            self.app.post('/api/keys/devices', {'stay_for': 'stale'})
        self.assertEqual(err.exception.code, 409)
        self.assertIn('home computers changed', str(err.exception))

    def test_a_device_the_node_refuses_to_remove_keeps_its_computer(self):
        f = self.app.fleet
        f.add_machine({'name': 'lab', 'label': 'Lab', 'target': 'node:lab', 'os': 'linux'}, by_user=False)
        real = nodes.control_call

        def refuse(method, path, *a, **kw):
            if path == '/devices/remove':
                raise OSError('That device could not be removed.')
            return real(method, path, *a, **kw)
        with mock.patch.object(nodes, 'control_call', refuse), self.assertRaises(server.HttpError):
            self.app.post('/api/keys/devices', {'remove': 'id-lab-0001'})
        self.assertIn('lab', f.order)

    def test_no_node_there_is_said_plainly(self):
        nodes.CONTROL = 'http://127.0.0.1:9'
        for call in (lambda: self.app.get('/api/keys/devices'), lambda: self.app.post('/api/pair_device', {}),
                     lambda: self.app.post('/api/keys/devices', {'remove': 'id-tower-0001'})):
            with self.assertRaises(server.HttpError) as e:
                call()
            self.assertEqual(e.exception.code, 502)
            self.assertIn('The node on this computer', str(e.exception))

    def test_an_answer_that_is_not_what_was_asked_for_is_not_passed_on(self):
        for fail in ((200, ['devices']), (200, {'ok': True, 'devices': 'many'}), (200, {'ok': True}), (500, {'error': 'x' * 900})):
            self.control.fail = fail
            for call in (lambda: self.app.get('/api/keys/devices'), lambda: self.app.post('/api/pair_device', {})):
                with self.assertRaises(server.HttpError) as e:
                    call()
                self.assertEqual(e.exception.code, 502, fail)
                self.assertLess(len(str(e.exception)), 300)

    def test_who_can_answer_while_this_home_computer_is_away(self):
        """Keys phase 4a: the node says which version each computer runs and whether it took the list of devices,
        and when it last signed that list. Both are passed on, and nothing else is."""
        import keys
        from tests.test_keys import NOW, dev
        self.control.devices = [dev('lab', ver='0.8.23', answers_away=True), dev('tower', ver='0.8.22', answers_away=False),
                                dev('mini'), dev('odd', answers_away='yes', ver=7)]
        self.control.roster = {'epoch': 1, 'seq': 4, 'at': NOW - 3600, 'expires': NOW + 6 * 86400, 'secret': 'x'}
        r = self.app.get('/api/keys/devices')
        self.assertEqual([(d['machine'], d.get('ver'), d.get('answers_away')) for d in r['devices']],
                         [('lab', '0.8.23', True), ('tower', '0.8.22', False), ('mini', None, None), ('odd', None, None)])
        self.assertEqual(r['roster'], {'epoch': 1, 'seq': 4, 'at': NOW - 3600, 'expires': NOW + 6 * 86400})
        machines = [{'name': n, 'label': n.capitalize()} for n in ('studio', 'lab', 'tower', 'mini', 'laptop')]
        rep = keys.readiness('both', machines, r['devices'], {'since': NOW - 30 * 86400, 'seen': {}}, NOW, home='studio')
        self.assertEqual([(m['name'], m['ver'], m['away']) for m in rep['machines']],
                         [('studio', None, None), ('lab', '0.8.23', True), ('tower', '0.8.22', False),
                          ('mini', None, None), ('laptop', None, None)])
        self.assertEqual([keys._row(m, NOW) for m in rep['machines']], [
            '  Studio  this home computer',
            '  Lab  paired, last connected with its key 1 minute ago (directly); can answer for its own chats while '
            'this home computer is away',
            '  Tower  paired, last connected with its key 1 minute ago (directly); needs an update before it can answer '
            'while this home computer is away',
            '  Mini  paired, last connected with its key 1 minute ago (directly)',
            '  Laptop  not paired'])
        # an older node says nothing of the kind, and nothing is made up
        self.control.roster = None
        self.control.devices = [dev('lab')]
        r = self.app.get('/api/keys/devices')
        self.assertEqual((r['roster'], sorted(r['devices'][0])),
                         (None, ['id', 'kind', 'last_seen', 'machine', 'name', 'paired', 'path', 'via']))
        for odd in ('soon', {'at': 'x', 'expires': 1}, {'at': True, 'expires': 2, 'epoch': 1, 'seq': 1}):
            self.control.roster = odd
            self.assertIsNone(self.app.get('/api/keys/devices')['roster'], odd)

    def test_the_control_api_is_only_ever_this_computer(self):
        for elsewhere in ('http://10.0.0.5:8137', 'https://127.0.0.1:8137', 'http://example.com', 'http://localhost.example.com:8137'):
            with self.assertRaises(OSError) as e:
                nodes.control_call('GET', '/devices', control=elsewhere)
            self.assertIn('not on this computer', str(e.exception), elsewhere)


class RealHubTest(unittest.TestCase):
    def test_a_server_that_a_test_starts_has_no_hub_to_talk_to(self):
        # also when the shell names the real one, and for every program that a test starts
        code = ('import sys, tests\nsys.path.insert(0, "server")\nimport nodes, serverctl\nprint(nodes.HUB, serverctl.HUB_URL)\n'
                'try:\n    nodes.hub_call("GET", "/internal/nodes")\nexcept OSError as e:\n    print(e)')
        for real in (None, 'http://127.0.0.1:8132'):
            env = {k: v for k, v in os.environ.items() if not k.startswith('SWITCHBOARD_HUB')}
            r = subprocess.run([sys.executable, '-c', code], env=dict(env, **({'SWITCHBOARD_HUB_URL': real} if real else {})),
                               cwd=Path(__file__).resolve().parents[1], capture_output=True, text=True)
            where, said = (r.stdout.splitlines() + ['', ''])[:2]
            self.assertEqual(where, 'http://127.0.0.1:1 http://127.0.0.1:1', r.stderr)
            self.assertIn('the hub is not reachable', said)
        self.assertEqual(os.environ['SWITCHBOARD_HUB_URL'], 'http://127.0.0.1:1')

    def test_a_test_without_its_own_node_cannot_reach_the_real_node(self):
        code = ('import sys, tests\nsys.path.insert(0, "server")\nimport nodes\nprint(nodes.CONTROL)\n'
                'try:\n    nodes.control_call("GET", "/devices")\nexcept OSError as e:\n    print(e)')
        for real in (None, 'http://127.0.0.1:8137'):
            env = {k: v for k, v in os.environ.items() if k != 'SWITCHBOARD_NODE_CONTROL'}
            r = subprocess.run([sys.executable, '-c', code], env=dict(env, **({'SWITCHBOARD_NODE_CONTROL': real} if real else {})),
                               cwd=Path(__file__).resolve().parents[1], capture_output=True, text=True)
            where, said = (r.stdout.splitlines() + ['', ''])[:2]
            self.assertEqual(where, 'http://127.0.0.1:1', r.stderr)
            self.assertTrue(said, 'control_call must fail on the closed port')
        self.assertEqual(os.environ['SWITCHBOARD_NODE_CONTROL'], 'http://127.0.0.1:1')


if __name__ == '__main__':
    unittest.main()
