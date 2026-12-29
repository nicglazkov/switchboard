"""Offline comparison. Run from a disposable account with a made-up home."""
import gc
import json
import os
import tempfile
from pathlib import Path
import sys
import time
import tracemalloc
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / 'server'))


def sample(count, total):
    import server
    app = object.__new__(server.App)
    app.fleet_open = lambda: True
    app.page_instance, app.page_rates, app.clock = 'fixture', {}, time.time
    app.fleet = f = server.fleet_mod.Fleet([dict(name=f'c{i}', label='Personal') for i in range(count)])
    for i, state in enumerate(f.state.values()):
        state.update(online=True, accounts=[dict(id='work', name='Work')],
                     sessions=[dict(sid=f'{i:08x}-1111-2222-3333-{n:012x}', status='idle', active=time.time())
                               for n in range(i, total, count)])
    # Replace only the snapshot source to reproduce the old account endpoint.
    def before():
        full = f.snapshot()['machines']
        with patch.object(f, 'account_snapshot', return_value=full):
            return app.accounts_view()
    result = dict(computers=count, chats=total)
    for label, read in [('before', before), ('after', app.accounts_view),
                        ('first_page', lambda: app.destinations({'limit': ['50']}, 'fixture')),
                        ('machine_page', lambda: app.destinations({'limit': ['50']}, 'fixture', computers=True))]:
        tracemalloc.start()
        try:
            start = time.perf_counter()
            data = read()
            result[label] = dict(ms=round((time.perf_counter() - start) * 1000, 2),
                                 peak_bytes=tracemalloc.get_traced_memory()[1])
        finally:
            tracemalloc.stop()
        if label in ('machine_page', 'first_page'):
            rows = data['machines' if label == 'machine_page' else 'rows']
            if len(rows) != min(50, count) or bool(data['after']) != (count > 50):
                raise ValueError('Wrong destination page')
        if label == 'before':
            original = data
        elif label == 'after' and original != data:
            raise ValueError('Legacy response changed')
    # Two independently scoped readers reconnect. Same account and
    # display names everywhere must never substitute one computer for another.
    started = time.perf_counter()
    for name in dict.fromkeys(('c0', 'c' + str(count - 1))):
        query = {'machine': [name], 'account': ['work']}
        for connected in (True, False, True):
            f.state[name]['online'] = connected
            page = app.destinations(query, 'first' if not connected else 'reconnected')
            if [(r['machine'], r['account'], r['online']) for r in page['rows']] != [(name, 'work', connected)] or page['after']:
                raise ValueError('Wrong computer after reconnect')
    result['scope_ms'] = round((time.perf_counter() - started) * 1000, 2)
    return result


def footprint(total):
    """Python allocations and process CPU for an idle interval and one board refresh."""
    import server
    tracemalloc.start()
    try:
        start = time.process_time()
        time.sleep(0.25)
        idle = time.process_time() - start
        start = time.process_time()
        fleet = server.fleet_mod.Fleet([dict(name='fixture', label='Sample')])
        state = next(iter(fleet.state.values()))
        state.update(online=True, sessions=[dict(sid=f'{i:08x}-1111-2222-3333-000000000000',
                                                 status='idle', active=1) for i in range(total)])
        board = fleet.snapshot()
        live, peak = tracemalloc.get_traced_memory()
        busy = time.process_time() - start
        del board, state, fleet
        gc.collect()
        return dict(chats=total, idle_cpu_ms=round(idle * 1000, 2), refresh_cpu_ms=round(busy * 1000, 2),
                    live_bytes=live, peak_bytes=peak, retained_bytes=tracemalloc.get_traced_memory()[0])
    finally:
        tracemalloc.stop()


if __name__ == '__main__':
    with tempfile.TemporaryDirectory() as home:
        os.environ.update(HOME=home, USERPROFILE=home, SB_HOME=home + '/fixture',
                          SWITCHBOARD_HUB_URL='http://127.0.0.1:1', XDG_STATE_HOME=home, SWITCHBOARD_NODE_CONTROL='http://127.0.0.1:1')
        if '--footprint' in sys.argv:
            for chats in (0, 10000):
                print(json.dumps(footprint(chats)))
        else:
            for machines in (1, 12, 10000):
                for chats in (0, 10000):
                    print(json.dumps(sample(machines, chats)))
