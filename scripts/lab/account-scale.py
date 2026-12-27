"""Offline comparison. Run from a disposable account with a made-up home."""
import json
from pathlib import Path
import sys
import time
import tracemalloc
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / 'server'))
import server  # noqa: E402


def sample(count, total):
    app = object.__new__(server.App)
    app.page_instance, app.page_rates, app.clock = 'fixture', {}, time.time
    app.fleet = f = server.fleet_mod.Fleet([dict(name=f'c{i}', label='Personal') for i in range(count)])
    for i, state in enumerate(f.state.values()):
        state.update(online=True, accounts=[dict(id='work', name='Work')],
                     sessions=[dict(sid=f'{i:08x}-1111-2222-3333-{n:012x}', status='idle', active=time.time())
                               for n in range(i, total, count)])
    # Replace only the snapshot source to reproduce the old account endpoint.
    def before():
        full = f.snapshot()['machines']
        with patch.object(f, '_machine_snap', return_value=full):
            return app.accounts_view()
    result = dict(computers=count, chats=total)
    for label, read in [('before', before), ('after', app.accounts_view),
                        ('first_page', lambda: app.destinations({'limit': ['50']}, 'fixture'))]:
        tracemalloc.start()
        start = time.perf_counter()
        data = read()
        result[label] = dict(ms=round((time.perf_counter() - start) * 1000, 2),
                             peak_bytes=tracemalloc.get_traced_memory()[1])
        tracemalloc.stop()
        if label == 'before':
            original = data
        elif label == 'after' and original != data:
            raise ValueError('Legacy response changed')
    return result


if __name__ == '__main__':
    for machines in (1, 12, 3000):
        for chats in (0, 30000):
            print(json.dumps(sample(machines, chats)))
