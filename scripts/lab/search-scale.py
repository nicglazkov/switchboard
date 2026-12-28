"""Time first and repeat searches over a disposable full-text index."""
import json
import os
from pathlib import Path
import sys
import tempfile
import time
from unittest.mock import patch


def measure(home, count):
    os.environ.update(HOME=home, USERPROFILE=home, SB_HOME=home + '/fixture',
                      SWITCHBOARD_HUB_URL='http://127.0.0.1:1', SWITCHBOARD_NODE_CONTROL='127.0.0.1:1')
    sys.path.insert(0, str(Path(__file__).resolve().parents[2] / 'agent'))
    import sb

    root = Path(home) / 'projects'
    folder = root / 'sample'
    folder.mkdir(parents=True)
    db = sb._search_make(Path(home) / 'search' / 'index')
    try:
        db.execute('BEGIN')
        for n in range(1, count + 1):
            path = folder / f'{n}.jsonl'
            path.touch()
            db.execute('INSERT INTO files(id,path,sid,agent,size,mtime,upto,folder) VALUES(?,?,?,?,0,?,0,?)',
                       (n, str(path), str(n), sb.AGENT_CLAUDE, path.stat().st_mtime, 'sample'))
            db.execute('INSERT INTO said0 VALUES(?,0,?,0,?)',
                       ((n << sb.SEARCH_BITS) | 1, n, 'common rare' if n == count else 'common'))
        db.execute('INSERT INTO fts(rowid,text) SELECT id,text FROM said0')
        db.execute('COMMIT')
        with patch.object(sb, 'projects_dirs', return_value=[root]), patch.object(sb, 'codex_accounts', return_value=[]):
            for query, expected in [('common', count), ('rare', 1), ('absent', 0)]:
                for run in (1, 2):
                    start = time.perf_counter()
                    page = sb._search(db, query, None, None, None, None, (None, None, False), 40, set())
                    ms = (time.perf_counter() - start) * 1000
                    if (page['total'] != expected or len(page['chats']) != min(expected, 40)
                            or page['more'] != (expected > 40) or page['partial']
                            or any(not c['hits'] for c in page['chats'])):
                        raise ValueError('Wrong search page')
                    print(json.dumps(dict(chats=count, query=query, run=run, ms=round(ms, 2), subsecond=ms < 1000)))
    finally:
        db.close()


if __name__ == '__main__':
    with tempfile.TemporaryDirectory() as home:
        measure(home, 10000)
