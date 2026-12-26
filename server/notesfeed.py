"""The daily look for newer model notes (docs/model-notes.md).

The notes ship with the server (model_notes.json). A newer file is published on a branch of a public
repository, and this fetches it once a day, in a thread of its own: GET /api/models only ever reads models.NOTES. The request is a plain
GET that says "Switchboard-server" and nothing else. What comes back is used only when it passes models.problems whole and
isn't older than the one fetched before. The last good one is kept in the state folder. For each model the note that was
checked last counts, the fetched or the shipped one, and one that was taken back stays away (models.merged).

SWITCHBOARD_RELEASES=off turns it off with the updates (releases.py). The setting model_notes_updates turns off only this."""
import json, threading, time, urllib.error, urllib.request
from pathlib import Path

import durable
import models
import releases

# "owner/name" of the public repository the notes are published in. None: nothing is asked, ever. The one place to set it;
# docs/settings.md names the address, so change it there too.
REPO = 'nicglazkov/switchboard'
BRANCH = 'model-notes'
PATH = 'v1/model_notes.json'  # a file in another form gets another folder, so older servers never see it
FILE = 'model_notes.json'     # in the state folder: {"looked": when, "file": the last good one}
SHIPPED = Path(models.__file__).resolve().parent / FILE
MAX_BYTES = 512 * 1024
MAX_SECONDS = 30
DAY, HOUR = 86400, 3600


def address():
    """Where the published notes are, or None when nothing is to be asked."""
    return f'https://raw.githubusercontent.com/{REPO}/{BRANCH}/{PATH}' if REPO and releases.repo() else None


class Stay(urllib.request.HTTPRedirectHandler):
    """The address is fixed, so an answer that points elsewhere is not followed."""
    def redirect_request(self, *a, **kw):
        return None


def _open(req, timeout):
    return urllib.request.build_opener(Stay(), urllib.request.HTTPSHandler(context=releases.context())).open(req, timeout=timeout)


def get(url, opener=None):
    """The parsed file at url. OSError when there's no answer, ValueError when it is too big, too slow or not JSON."""
    req = urllib.request.Request(url, headers={'User-Agent': 'Switchboard-server'})
    end, raw = time.monotonic() + MAX_SECONDS, b''
    with (opener or _open)(req, timeout=10) as resp:
        while chunk := resp.read1(65536):
            raw += chunk
            if len(raw) > MAX_BYTES:
                raise ValueError('the file is too big')
            if time.monotonic() > end:
                raise ValueError('the answer took too long')
    try:
        return json.loads(raw.decode('utf-8'))
    except RecursionError:
        raise ValueError('not a notes file')


class Feed:
    def __init__(self, state_dir, on=lambda: True, opener=None, clock=time.time, log=print):
        self.path, self.on, self.opener, self.clock, self.log = Path(state_dir) / FILE, on, opener, clock, log
        self.file, self.looked, self.tried, self.have = None, 0, None, 0
        try:
            self.shipped = json.loads(SHIPPED.read_text(encoding='utf-8'))
        except (OSError, ValueError, RecursionError):
            self.shipped = None

    def start_from_disk(self):
        """The last good copy, checked again: an update of the server may have brought newer notes or stricter checks."""
        d = durable.load(self.path, {}, dict)[0]
        self.looked = d['looked'] if isinstance(d.get('looked'), (int, float)) and not isinstance(d.get('looked'), bool) else 0
        self._take(d.get('file'))

    def _take(self, data):
        """Use a file that is good and newer than the last one. What was wrong with it otherwise."""
        wrong = models.problems(data, self.clock())
        if wrong:
            return wrong[0]
        made = models.notes_time(data)
        if made <= self.have:
            return None
        models.NOTES = models.good_notes(models.merged(data, self.shipped))  # one step: a request sees the old notes or the new ones
        self.have, self.file = made, data
        return None

    def tick(self):
        """Look if it's time to."""
        url, now = address(), self.clock()
        if not url or not self.on() or 0 <= now - self.looked < DAY or (self.tried is not None and 0 <= now - self.tried < HOUR):
            return
        self.tried = now
        try:
            wrong = self._take(get(url, self.opener))
        except urllib.error.HTTPError as e:  # an answer: there is no file
            wrong = f'GitHub said {e.code}'
        except ValueError as e:
            wrong = f'not a usable file ({type(e).__name__})'
        except Exception as e:  # nobody answered: again in an hour
            self.log(f'model notes: no answer ({type(e).__name__}), the ones here stay')
            return
        self.looked = now
        if wrong:
            self.log(f'model notes: the published file was not used: {wrong}')
        try:
            durable.put(self.path, json.dumps({'looked': now, 'file': self.file}), force=True)
        except OSError as e:
            self.log(f'model notes: could not be saved ({type(e).__name__})')

    def start(self, first=90, every=600):
        def run():
            wait = first
            try:
                self.start_from_disk()
            except Exception as e:
                self.log(f'model notes: the saved copy was not used ({type(e).__name__})')
            while True:
                time.sleep(wait)
                wait = every
                try:
                    self.tick()
                except Exception as e:
                    self.log(f'model notes: the look failed ({type(e).__name__})')
        threading.Thread(target=run, daemon=True).start()
