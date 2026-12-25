import os

# The tests never ask GitHub for releases (server/releases.py); a test that wants them says so.
os.environ.setdefault('SWITCHBOARD_RELEASES', 'off')

from . import temproot  # noqa: E402,F401  every temp folder of the run in one place, removed at exit
from . import no_tasks  # noqa: E402,F401  and never this computer's real tasks and services

import socket  # noqa: E402

# http.server looks up this computer's name for every server a test starts, which takes many seconds where DNS is slow
socket.getfqdn = lambda name='': name or 'localhost'
