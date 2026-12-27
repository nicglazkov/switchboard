import os

# The tests never ask GitHub for releases (server/releases.py); a test that wants them says so.
os.environ.setdefault('SWITCHBOARD_RELEASES', 'off')

# A server that a test starts never talks to this computer's real hub or real node: on a home computer it would take
# over the machines linked there or change paired devices. Nothing listens here. Set whatever the shell has, and first:
# server/nodes.py reads them once, when it is imported. A test with a hub or node of its own says so.
os.environ['SWITCHBOARD_NO_SCOPE'] = '1'  # and never a systemd scope of this computer's (agent/sb.py chat_scope)
os.environ['SWITCHBOARD_HUB_URL'] = 'http://127.0.0.1:1'
os.environ['SWITCHBOARD_NODE_CONTROL'] = 'http://127.0.0.1:1'

from . import temproot  # noqa: E402,F401  every temp folder of the run in one place, removed at exit
from . import no_tasks  # noqa: E402,F401  and never this computer's real tasks and services

import socket  # noqa: E402

# http.server looks up this computer's name for every server a test starts, which takes many seconds where DNS is slow
socket.getfqdn = lambda name='': name or 'localhost'
