"""Board contract and wire replay. No dependency on a JSON schema package."""
import hashlib
import http.client
import json
from pathlib import Path
import random
import re
import threading
import unittest

from tests import test_started as started
from tests import test_v2_live as live
import board_stream

CONTRACT = json.loads((Path(__file__).resolve().parents[1] / 'server/board-replies.json').read_text())
DEFS = CONTRACT['$defs']
TYPES = {str: 'string', int: 'integer', float: 'number', bool: 'boolean', dict: 'object', list: 'array', type(None): 'null'}


def matches(value, spec):
    if '$ref' in spec:
        return matches(value, DEFS[spec['$ref'].split('/')[-1]])
    if 'oneOf' in spec:
        return sum(matches(value, choice) for choice in spec['oneOf']) == 1
    if 'enum' in spec and value not in spec['enum']:
        return False
    if 'const' in spec and (type(value) is not type(spec['const']) or value != spec['const']):
        return False
    if 'type' in spec:
        allowed = spec['type']
        if isinstance(allowed, str):
            allowed = [allowed]
        if TYPES[type(value)] not in allowed and not (type(value) is int and 'number' in allowed):
            return False
    if isinstance(value, dict):
        fields = spec.get('properties', {})
        return (all(k in value for k in spec.get('required', []))
                and (spec.get('additionalProperties', True) or value.keys() <= fields.keys())
                and all(matches(value[k], fields[k]) for k in fields.keys() & value.keys()))
    if isinstance(value, list):
        return (spec.get('minItems', 0) <= len(value) <= spec.get('maxItems', len(value))
                and all(matches(x, spec.get('items', {})) for x in value)
                and all(matches(x, f) for x, f in zip(value, spec.get('prefixItems', []))))
    if isinstance(value, str):
        return len(value) >= spec.get('minLength', 0) and re.fullmatch(spec.get('pattern', r'(?s).*'), value) is not None
    return 'minimum' not in spec or value >= spec['minimum']


def digest(raw):
    return hashlib.sha256(raw).hexdigest()


def replay(old, frame):
    if frame['base']:
        assert digest(old) == frame['base']
    else:
        old = b''
    raw = b''.join(p.encode() if isinstance(p, str) else old[p[0]:p[0] + p[1]] for p in frame['parts'])
    assert digest(raw) == frame['id'] and len(raw) == frame['size']
    assert json.loads(raw)['v'] == frame['v']
    return raw


class Replay(unittest.TestCase):
    def test_helper_diff_roundtrip_reorder_delete_and_periodic_full(self):
        import fleet
        from agent import sb
        rows = [{'sid': str(i), 'text': 'x' * 500} for i in range(100)]
        state = dict(online=True, sessions=rows, features=['list_changes'], _full_list_due=300)
        base = fleet._session_base(state, 10)
        current = rows[1:][::-1] + [{'sid': '0', 'text': 'edited'}]
        full = sb._list_changes(current, None)
        diff = sb._list_changes(current, list(base))
        self.assertLess(len(json.dumps(diff)) + len(json.dumps(list(base))), len(json.dumps(full)) // 4)
        self.assertEqual(fleet._expand_sessions(diff, base)['sessions'], current)
        self.assertEqual(fleet._session_base(state, 300), {})
        self.assertEqual(fleet._session_base(dict(state, online=False), 1), {})
        with self.assertRaises(ValueError):
            fleet._expand_sessions({'session_changes': [-1]}, base)

    def test_identical_snapshot_needs_no_chunk_scan(self):
        from unittest.mock import patch
        history = board_stream.History()
        board = dict(v=7, sessions=[dict(title='First'), dict(title='Second')])
        raw = replay(b'', history.frame(board, ''))
        with patch.object(board_stream, 'chunks', side_effect=AssertionError('scanned twice')):
            same = history.frame(board, digest(raw))
        self.assertEqual(same['parts'], [[0, len(raw)]])
        self.assertEqual(replay(raw, same), raw)

    def test_design_examples(self):
        raw = b''
        activities = set()
        for example in CONTRACT['examples']:
            self.assertTrue(matches(example, CONTRACT))
            if 'parts' in example:
                raw = replay(raw, example)
                self.assertTrue(matches(json.loads(raw), DEFS['Board']))
            for m in example.get('machines', []):
                activities.update(s['activity'] for s in m['sessions'])
        self.assertEqual(activities, set(DEFS['Chat']['properties']['activity']['enum']))

    def test_latency_exercise_delivers_the_same_edits(self):
        try:
            (Path(__file__).resolve().parents[1] / 'scripts/checks/board_latency.py').stat()
        except FileNotFoundError:
            self.skipTest('The latency exercise is not included in this export')
        from scripts.checks.board_latency import measure
        for changes in (False, True):
            results = measure(changes, edits=2, count=16)
            self.assertEqual(len(results), 2)
            self.assertTrue(all(ms >= 0 and size > 0 for ms, size in results))

    def test_one_edit_does_not_send_the_other_chats(self):
        history = board_stream.History()
        rows = [dict(sid=str(i), title=f'Unchanged {i}') for i in range(100)]
        board = dict(v=5, machines=[dict(name='work', sessions=rows)])
        raw = board_stream.encode(board)
        history.remember(raw)
        rows[50]['title'] = 'Changed'
        board['v'] = 8
        frame = history.frame(board, digest(raw))
        self.assertNotIn('Unchanged', json.dumps(frame))
        self.assertEqual(replay(raw, frame), board_stream.encode(board))

    def test_random_edits_and_reconnect_from_any_recent_board(self):
        rng = random.Random(210)
        history = board_stream.History(8)
        board = CONTRACT['examples'][1]
        board = json.loads(json.dumps(board))
        previous = [b'']
        for step in range(3000):
            board['v'] += rng.randrange(4)
            board['now'] += 1
            computers = board['machines']
            m = rng.choice(computers)
            rows = m['sessions']
            action = rng.randrange(9)
            if not rows or (action < 2 and len(rows) < 30):
                rows.append(dict(sid=str(step % 43), title='Text }, { 🐈\n' + str(step), activity='quiet', cache='warm'))
            elif action == 2:
                rows.pop(rng.randrange(len(rows)))
            elif action == 3:
                rng.shuffle(rows)
            elif action == 4:
                computers.reverse()
            elif action == 5:
                m['online'] = not m['online']
            elif action == 6:
                board['prefs']['sub_notify'] = not board['prefs']['sub_notify']
            elif action == 7:
                rng.choice(rows)['parent'] = dict(machine='work', sid=str(step))
            else:
                rng.choice(rows)['activity'] = 'working'
            board['summary']['sessions'] = sum(len(c['sessions']) for c in computers)
            old = rng.choice(previous) if step % 5 == 0 else previous[-1]
            frame = json.loads(json.dumps(history.frame(board, digest(old))))
            self.assertTrue(matches(frame, DEFS['Frame']))
            raw = replay(old, frame)
            self.assertEqual(raw, json.dumps(board).encode())
            previous = previous[-14:] + [raw]
        self.assertEqual(history.frame(board, digest(b'unknown'))['base'], '')
        self.assertEqual(board_stream.History().frame(board, digest(raw))['base'], '')


class Visibility(started.Base):
    def test_full_route_is_the_oracle(self):
        app = self.make()
        self.chat(started.A)
        child = self.chat(started.B, machine='tower', spawn='sdk', title='Private text')
        self.chat(started.C, machine='tower')
        app.feat.subs._link('tower/' + started.C, dict(machine='desk', sid=started.A, by='chat', at=self.now[0], id='sub'))
        app.fleet.poll()
        raw = app.get('/api/sessions', {'changes': ['1']})
        self.assertNotIn(b'Private text', raw)
        for show, status, visible in [(True, 'idle', True), (False, 'idle', False), (False, 'waiting', True),
                                      (False, 'busy', False)]:
            child.update(status=status)
            app.fleet.poll()
            app.post('/api/prefs', {'show_all_chats': show, 'hide_alert_text': not show})
            board = app.get('/api/sessions')
            self.assertTrue(matches(board, DEFS['Board']))
            rows = {s['sid']: s for m in board['machines'] for s in m['sessions']}
            self.assertEqual(rows[started.C]['parent']['sid'], started.A)
            self.assertEqual(rows[started.A]['subs']['total'], 1)
            frame = app.boards.frame(board, digest(raw))
            self.assertEqual(frame['base'], digest(raw))
            raw = replay(raw, frame)
            self.assertEqual(json.loads(raw), json.loads(json.dumps(board)))
            self.assertEqual(b'Private text' in raw, visible)
            if not visible:
                self.assertNotIn('Private text', json.dumps(frame))


class Wire(live.ServerBase):
    def test_real_legacy_and_changes_replies(self):
        self.f.sessions['desk'] = [live.live(1)]
        self.app.fleet.poll()
        self.assertTrue(matches(self.app.get('/api/summary'), DEFS['Summary']))
        srv = live.server.make_server('127.0.0.1', 0, self.app)
        threading.Thread(target=srv.serve_forever, daemon=True).start()
        self.addCleanup(srv.server_close)
        self.addCleanup(srv.shutdown)

        def get(path):
            conn = http.client.HTTPConnection('127.0.0.1', srv.server_address[1], timeout=5)
            self.addCleanup(conn.close)
            conn.request('GET', path)
            response = conn.getresponse()
            self.addCleanup(response.close)
            self.assertEqual(response.status, 200)
            return response

        def data(response):
            for _ in range(128):
                line = response.readline()
                if not line:
                    break
                if line.startswith(b'data:'):
                    return json.loads(line[5:])
            self.fail('missing stream event')

        raw = get('/api/sessions?changes=1').read()
        self.assertTrue(matches(json.loads(raw), DEFS['Board']))
        self.assertTrue(matches(data(get('/api/stream')), DEFS['Hint']))
        response = get('/api/stream?changes=1&since=' + digest(raw))
        for row in (None, live.live(2, 'busy')):
            if row:
                self.f.sessions['desk'].append(row)
                self.app.fleet.poll()
            frame = data(response)
            self.assertTrue(matches(frame, DEFS['Frame']))
            self.assertEqual(frame['base'], digest(raw))
            raw = replay(raw, frame)
            self.assertTrue(matches(json.loads(raw), DEFS['Board']))
        self.assertEqual(len(json.loads(raw)['machines'][0]['sessions']), 2)
