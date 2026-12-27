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
        self.recent = OrderedDict()
        self.entries = 0

    def remember(self, raw, previous=None):
        key = hashlib.sha256(raw).hexdigest()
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

    def frame(self, board, since):
        with self.lock:
            previous = self.recent.get(since)
        raw = encode(board)
        key, parts = self.remember(raw, previous)
        if not previous:
            parts = [raw.decode('ascii')]
        return dict(changes=1, v=board['v'], base=since if previous else '',
                    id=key, size=len(raw), parts=parts)
