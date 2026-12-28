"""Deltas of the *finished*, app-visible JSON. No second implementation of board policy.

Index rows, not session IDs (which can repeat across computers). A run of unchanged
rows costs one pair of byte offsets even on a large board. Moving a row just moves
its reference. History holds fingerprints and offsets, never old titles or text.
"""
import hashlib
import json
import re
import threading
from collections import OrderedDict
from concurrent.futures import Future

# json.dumps emits ASCII. Split at object rows and a few busy sections of the
# envelope. Even a split inside quoted text is harmless: copies are byte exact.
_BOUNDARY = re.compile(rb'}, {|\[\{|}\]|, "(?:now|summary|prefs|alerts|groups|budget|v|cleanup|master_jobs)": ')


def encode(board):
    return json.dumps(board).encode('ascii')


def chunks(raw):
    start = 0
    for hit in _BOUNDARY.finditer(raw):
        end = hit.start() + 1
        if end > start:
            yield start, raw[start:end]
        start = end
    if start < len(raw):
        yield start, raw[start:]


class History:
    def __init__(self, limit=64):
        self.lock = threading.Lock()
        self.limit = limit
        self.builds = {}
        self.recent = OrderedDict()
        self.entries = 0

    def remember(self, raw, previous=None, key=None):
        key = key or hashlib.sha256(raw).hexdigest()
        index, parts = {}, []
        literal = bytearray()
        for pos, chunk in chunks(raw):
            digest = hashlib.sha256(chunk).digest()
            index[digest] = pos
            if not previous:
                continue
            offset = previous.get(digest)
            if offset is None:
                literal.extend(chunk)
                continue
            if literal:
                parts.append(literal.decode('ascii'))
                literal.clear()
            if parts and isinstance(parts[-1], list) and sum(parts[-1]) == offset:
                parts[-1][1] += len(chunk)
            else:
                parts.append([offset, len(chunk)])
        if literal:
            parts.append(literal.decode('ascii'))
        with self.lock:
            self.entries -= len(self.recent.pop(key, {}))
            self.recent[key] = index
            self.entries += len(index)
            while len(self.recent) > self.limit or self.entries > 100_000:
                self.entries -= len(self.recent.popitem(last=False)[1])
        return key, parts

    def change(self, version, build, since):
        # Only overlapping readers share a board. History must never keep its text.
        with self.lock:
            first = version not in self.builds
            if first:
                self.builds[version] = Future()
            pending = self.builds[version]
        if first:
            try:
                board = build()
                pending.set_result((board['v'], encode(board)))
            except BaseException as exc:
                pending.set_exception(exc)
                raise
            finally:
                with self.lock:
                    del self.builds[version]
        current, raw = pending.result()
        return self._frame(current, raw, since)

    def frame(self, board, since):
        return self._frame(board['v'], encode(board), since)

    def _frame(self, version, raw, since):
        key = hashlib.sha256(raw).hexdigest()
        with self.lock:
            previous = self.recent.get(since)
            if previous and key == since:
                self.recent.move_to_end(key)
                return dict(changes=1, v=version, base=key, id=key, size=len(raw), parts=[[0, len(raw)]])
        _, parts = self.remember(raw, previous, key)
        if not previous:
            parts = [raw.decode('ascii')]
        return dict(changes=1, v=version, base=since if previous else '',
                    id=key, size=len(raw), parts=parts)
