"""File admission at home. One database per home, no file or device identifiers."""
import datetime
import http.client
import sqlite3
import threading
import time
from contextlib import closing
from pathlib import Path
from urllib.parse import urlsplit

from nodes import RELAY_SLOW_BYTES as SOFT, RELAY_STOP_BYTES as HARD, relay_file
import releases

RATE = 256_000
FULL = ("This file won't fit in this month's 1 GB relay allowance. Connect directly on the same "
        "network or with Tailscale, use your own relay, or try next month. Chats still work.")
BUSY = ("The shared relay can't take files right now. Connect directly, use your own relay or try later. "
        "Chats still work.")
_lock = threading.Lock()
_next = {}


class Refused(Exception):
    pass


def guard(url):
    # No cookies, credentials, identifying headers, redirects or file metadata.
    if not isinstance(url, str) or not url:
        return False
    try:
        host = urlsplit(url).hostname
    except ValueError:
        return False
    if not host:
        return False
    conn = http.client.HTTPSConnection(host, 8443, timeout=3, context=releases.context())
    try:
        conn.request('GET', '/files')
        response = conn.getresponse()
        return response.status == 200 and response.read(8).strip() == b'open'
    except (OSError, ValueError, http.client.HTTPException):
        return False
    finally:
        conn.close()


class Meter:
    def __init__(self, root, month=None, clock=time.monotonic, sleep=time.sleep):
        self.db = Path(root) / 'relay-files.sqlite'
        self.month = month or (lambda: datetime.datetime.now(datetime.timezone.utc).strftime('%Y-%m'))
        self.clock, self.sleep = clock, sleep

    def take(self, size=0, relayed=False, commit=True):
        if type(size) is not int or size < 0:
            raise Refused('Check the file size and try again.')
        if not relayed:
            size = 0
        month = self.month()
        used = 0
        if not relay_file('switchboard', 0, size, available=True)['fits']:
            raise Refused(FULL)
        if (commit and size) or self.db.exists():
            try:
                with closing(sqlite3.connect(str(self.db), isolation_level=None)) as db:
                    db.execute('BEGIN IMMEDIATE')
                    month = self.month()
                    db.execute('CREATE TABLE IF NOT EXISTS total (month TEXT PRIMARY KEY, bytes INTEGER NOT NULL)')
                    row = db.execute('SELECT bytes FROM total WHERE month=?', (month,)).fetchone()
                    used = row[0] if row else 0
                    if not relay_file('switchboard', used, size, available=True)['fits']:
                        raise Refused(FULL)
                    if commit and size:
                        db.execute('DELETE FROM total WHERE month < ?', (month,))
                        db.execute('INSERT OR REPLACE INTO total VALUES (?,?)', (month, used + size))
                    db.commit()
            except sqlite3.Error as exc:
                raise Refused("Can't check relay usage. Check storage on the home computer or connect directly.") from exc
        slow = min(size, max(0, used + size - SOFT))
        total = used + (size if commit else 0)
        return dict(month=month, used=total, left=HARD-total, slow=slow, relayed=relayed)

    def pace(self, count):
        # Share the slower lane across concurrent transfers, never across chats.
        if count:
            with _lock:
                now = self.clock()
                end = max(now, _next.get(self.db, now)) + count / RATE
                _next[self.db] = end
            self.sleep(max(0, end - self.clock()))


def admit(root, nodes, port, machine, size, commit=True, available=guard):
    meter = Meter(root)
    try:
        state = nodes.control_call('GET', '/file-path/' + str(port), timeout=2)
    except OSError:
        # Older helpers have no public service. Never infer a relay from a client header.
        try:
            state = nodes.connection()
        except OSError:
            return None, 0  # nothing comes through a relay while the helper that carries it is away
        if state.get('method') == 'switchboard':
            raise Refused('Update the home helper to check the file connection.')
        return None, 0
    if state.get('method') != 'switchboard':
        return None, 0
    path = state.get('path')
    if path not in ('local', 'direct', 'relay'):
        raise Refused('Still checking the connection. Try the file again in a moment.')
    relayed = path == 'relay'
    if machine and not relayed:
        try:
            paths = [d.get('path') for d in nodes.devices()['devices'] if d.get('machine') == machine]
            if paths and not any(p in ('direct', 'relay') for p in paths):
                raise Refused('Check the connection to the other computer and try again.')
            relayed = 'relay' in paths
        except OSError as exc:
            raise Refused('Check the connection to the other computer and try again.') from exc
    if not relayed:
        return None, 0
    # The hard limit takes precedence even if the shared gate is unavailable.
    preview = meter.take(size, True, False)
    if not available(state.get('url')):
        raise Refused(BUSY)
    return meter, (meter.take(size, True) if commit else preview)['slow']
