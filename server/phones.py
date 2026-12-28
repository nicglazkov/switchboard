"""Which phone each push token belongs to, so that a phone taken off the list of paired devices gets nothing more.

An app that is paired sends its device id with every token (`device`: 64 hex digits, the id the node lists it under).
The id is kept beside the token, in devices.json and widget_tokens.json, and beside a Live Activity's token on its
job. `paired: true` there means the node had it on its list at some point: when it is not listed any more it was
removed, also when that was done without this server (`switchboard-node` on the command line).

What was removed is remembered in removed_phones.json ({"devices": {id: when}, "tokens": {sha256: when}}). A removed
phone can still reach this server by address, and its app would hand its token over again the next time it opens."""
import hashlib, threading, time, traceback

import nodes as nodes_mod

FILES = (('devices.json', 'alerts'), ('widget_tokens.json', 'widgets'))
REMOVED = 'removed_phones.json'
REMOVED_KEEP = 200
ASK_AGAIN = 60  # seconds before a node that did not answer is asked again ahead of a push
REMOVED_WORDS = ('This phone was removed from the home computer, so it gets no notifications. '
                 'Pair it again to turn them back on.')


def token_id(tok):
    """What the apps call a token by: they are never shown the token itself."""
    return hashlib.sha256(str(tok).encode()).hexdigest()[:16]


def _hash(tok):
    return hashlib.sha256(str(tok).encode()).hexdigest()


class Phones:
    def __init__(self, app, http_error):
        self.app, self.HttpError = app, http_error
        self.removals = 0
        self.lock = threading.RLock()  # removed_phones.json: read, change and save as one step
        self._silent = float('-inf')  # when the node last did not answer

    def named(self, result):
        names = self.app._load_json('phone-names.json')
        rows = [dict(row) for row in result['devices']]
        result = dict(result, devices=rows)
        for row in rows:
            if row.get('kind') == 'phone':
                row['name'] = names.get(row['id']) or row.get('name') or 'Phone'
            elif row.get('kind') == 'computer':
                # The node remembers the pairing name. Settings changes the fleet label.
                machines = getattr(getattr(self.app, 'fleet', None), 'machines', {})
                label = (machines.get(row.get('machine')) or {}).get('label')
                row['name'] = label or row.get('name') or 'Computer'
        used = set()
        for row in sorted(rows, key=lambda r: (r.get('kind') == 'phone', r['id'])):
            if row.get('kind') not in ('computer', 'phone'):
                continue
            base = row['name']
            n = 1
            while row['name'].casefold() in used:
                n += 1
                row['name'] = f'{base} ({n})'
            if n > 1:
                row['given'] = base
            used.add(row['name'].casefold())
        return result

    def rename(self, body):
        dev, name = body.get('rename'), body.get('name')
        if not isinstance(name, str) or not name.strip() or len(name) > 64 or not name.isprintable():
            raise self.HttpError(400, 'Use a name with 1 to 64 characters.')
        if not isinstance(dev, str) or not nodes_mod.DEVICE_ID_RE.fullmatch(dev):
            raise self.HttpError(400, 'Choose a paired phone or tablet.')
        if not any(r['id'] == dev and r.get('kind') == 'phone' for r in nodes_mod.devices()['devices']):
            raise self.HttpError(409, 'Check the paired devices again.')
        clean = name.strip()
        with self.app.prefs_lock:
            names = self.app._load_json('phone-names.json')
            names[dev] = clean
            self.app._save_json('phone-names.json', names)
        dev_lock = getattr(self.app, 'devices_lock', None)
        if dev_lock is not None:
            with dev_lock:
                for file, _ in FILES:
                    d = self.app._load_json(file)
                    changed = False
                    for r in d.values():
                        if isinstance(r, dict) and r.get('device') == dev and r.get('name') != clean:
                            r['name'] = clean
                            changed = True
                    if changed:
                        self.app._save_json(file, d)
        # Update the node's paired list and signed offline roster when the node supports it; older or offline nodes
        # still keep the rename in phone-names.json without failing.
        try:
            nodes_mod.device_rename(dev, clean)
        except OSError:
            pass
        return {'ok': True}

    def listed(self):
        """{id: name} of the paired devices, or None when that is not known: the node did not answer (keys are off, it
        is down, or it cannot read its list), or its list is empty. A node from before #160 also answers with an empty
        list when it cannot read it, so an empty one never counts as "every phone was removed"."""
        try:
            return {d['id']: d.get('name') for d in self.named(nodes_mod.devices())['devices']} or None
        except OSError:
            return None

    # ---- what was removed
    def _removed(self):
        d = self.app._load_json(REMOVED)
        return {k: dict(d[k]) if isinstance(d.get(k), dict) else {} for k in ('devices', 'tokens')}

    def _remember(self, devs, toks):
        with self.lock:
            self.removals += 1
            d, now = self._removed(), self.app.clock()
            d['devices'].update({x: now for x in devs})
            d['tokens'].update({_hash(t): now for t in toks})
            self.app._save_json(REMOVED, {k: dict(list(v.items())[-REMOVED_KEEP:]) for k, v in d.items()}, force=True)

    def _back(self, dev, tok):
        with self.lock:
            d = self._removed()
            if dev in d['devices'] or _hash(tok) in d['tokens']:
                d['devices'].pop(dev, None)
                d['tokens'].pop(_hash(tok), None)
                self.app._save_json(REMOVED, d, force=True)

    def is_removed(self, dev):
        return dev in self._removed()['devices']

    # ---- a phone hands over a token
    def claim(self, dev, tok):
        """The fields to keep beside a token that a phone just sent: {'device', 'paired'}, or {} for an app that
        names no device. HttpError 403 for a phone that was removed, until it is paired again."""
        if dev is not None and not (isinstance(dev, str) and nodes_mod.DEVICE_ID_RE.fullmatch(dev)):
            raise self.HttpError(400, 'bad device id')
        with self.lock:
            before = self.removals
        listed = self.listed() if dev else None
        with self.lock:
            return self._claim(dev, tok, listed if before == self.removals else None)

    def _claim(self, dev, tok, listed):
        gone = self._removed()
        if listed is not None and dev in listed:
            self._back(dev, tok)
            return {'device': dev, 'paired': True}
        if dev in gone['devices'] or _hash(tok) in gone['tokens']:
            raise self.HttpError(403, REMOVED_WORDS)
        return {'device': dev} if dev else {}

    # ---- a phone was removed
    def forget(self, devs):
        """Every token of these devices goes: alerts, widgets and Live Activities."""
        devs, toks = set(devs), []
        app = self.app
        with app.devices_lock:
            for file, _ in FILES:
                d = app._load_json(file)
                out = [t for t, r in d.items() if isinstance(r, dict) and r.get('device') in devs]
                if out:
                    app._save_json(file, {t: r for t, r in d.items() if t not in out})
                    toks += out
        with app.jobs_lock:  # (none while jobs.json would not open: those go when it does, App._take_jobs)
            live = [j for j in app.jobs.values() if j.get('live') and j.get('live_device') in devs]
            for j in live:
                toks.append(j.pop('live'))
                j.pop('live_device', None)
            if live:
                app._jobs_save()
        self._remember(devs, toks)
        return len(toks)

    def sync(self):
        """Before a push: forget the phones that were paired and are not on the node's list any more. When the list
        is not known (listed), every phone stays."""
        rows = []
        for file, _ in FILES:
            rows += [(file, t, r) for t, r in self.app._load_json(file).items() if isinstance(r, dict) and r.get('device')]
        with self.app.jobs_lock:
            live = {j['live_device'] for j in self.app.jobs.values() if j.get('live') and j.get('live_device') and j.get('live_paired')}
        if not (rows or live) or time.monotonic() - self._silent < ASK_AGAIN:
            return
        listed = self.listed()
        if listed is None:
            self._silent = time.monotonic()
            return
        gone = {r['device'] for _, _, r in rows if r.get('paired') and r['device'] not in listed} | {d for d in live if d not in listed}
        new = {(f, t) for f, t, r in rows if not r.get('paired') and r['device'] in listed}
        if new:  # the node was down when the phone registered
            with self.app.devices_lock:
                for file in {f for f, _ in new}:
                    d = self.app._load_json(file)
                    for t in [t for f, t in new if f == file and t in d]:
                        d[t]['paired'] = True
                    self.app._save_json(file, d)
        if gone:
            self.forget(gone)

    def sync_quietly(self, log):
        try:
            self.sync()
        except Exception:
            log('phones: ' + traceback.format_exc(limit=2))

    # ---- Settings
    def view(self):
        """GET /api/push/devices: every token kept, by an id that is not the token. `known`: its device is on the
        paired list; null when it named one and the node did not answer."""
        listed, out = None, []
        names = self.app._load_json('phone-names.json')
        rows = [(what, t, r) for file, what in FILES for t, r in self.app._load_json(file).items() if isinstance(r, dict)]
        if any(r.get('device') for _, _, r in rows):
            listed = self.listed()
        for what, tok, r in rows:
            dev = r.get('device')
            known = False if not dev else None if listed is None else dev in listed
            shown = (listed or {}).get(dev) or (names.get(dev) if isinstance(names, dict) else None) or r.get('name') or 'iPhone'
            out.append({'id': token_id(tok), 'kind': what, 'name': shown,
                        'device': dev, 'known': known, 'added': r.get('added')})
        return {'ok': True, 'devices': sorted(out, key=lambda x: -(x['added'] if isinstance(x['added'], (int, float)) else 0))}

    def remove(self, tid):
        """POST /api/push/devices {"remove": id}: this one token goes. Not remembered as removed: a phone still in
        use gives its token again when its app opens."""
        for file, _ in FILES:
            tok = next((t for t in self.app._load_json(file) if token_id(t) == tid), None)
            if tok:
                self.app.token_gone(file, tok)
                return {'ok': True}
        raise self.HttpError(404, "That phone isn't on the list anymore.")
