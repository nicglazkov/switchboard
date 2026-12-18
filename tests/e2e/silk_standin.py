"""A local stand-in for an Anthropic-compatible API with Silk Compute's account endpoints, for the Silk Compute
preset's end-to-end check (docs/features/silk.md). Nothing here talks to the real service.

    python3 silk_standin.py <port> <key> <log file>

GET /models and GET /v1/balance answer as Silk's public docs show them; POST /v1/messages answers every message
with "pong" (streamed or not). Each request is written to the log as one JSON line: method, path, the model asked
for, and whether the right key came with it (never the key itself)."""
import json
import sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

PORT, KEY, LOG = int(sys.argv[1]), sys.argv[2], sys.argv[3]
MODELS = ['deepseek-v4.1-flash-1214-uncensored', 'kimi-k3.1-pro-uncensored', 'glm-5.3-uncensored',
          'glm-5.3-flash-uncensored', 'qwen4-35b-a3b-uncensored', 'hy4-uncensored']


class H(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def _auth(self):
        got = self.headers.get('x-api-key') or (self.headers.get('Authorization') or '').removeprefix('Bearer ')
        return got == KEY

    def _note(self, **kw):
        with open(LOG, 'a') as f:
            f.write(json.dumps(dict({'method': self.command, 'path': self.path, 'key_ok': self._auth()}, **kw)) + '\n')

    def _json(self, code, body):
        b = json.dumps(body).encode()
        self.send_response(code)
        self.send_header('Content-Type', 'application/json')
        self.send_header('Content-Length', str(len(b)))
        self.end_headers()
        self.wfile.write(b)

    def do_GET(self):
        self._note()
        if not self._auth():
            return self._json(401, {'error': {'message': 'bad key', 'type': 'authentication_error', 'code': 'invalid_api_key'}})
        if self.path in ('/models', '/v1/models'):
            return self._json(200, {'object': 'list', 'data': [
                {'id': m, 'object': 'model', 'pricing': {'prompt': '0.0000001', 'input_cache_read': '0', 'completion': '0.0000003'}}
                for m in MODELS]})
        if self.path == '/v1/balance':
            return self._json(200, {'object': 'balance', 'currency': 'usd', 'balance': 42.5,
                                    'plan': {'remaining': 3.75, 'resets_at': '2027-01-01T00:00:00.000Z'}})
        return self._json(404, {'error': {'message': 'not found', 'type': 'not_found', 'code': 'not_found'}})

    def do_HEAD(self):
        self.send_response(200)
        self.end_headers()

    def do_POST(self):
        n = int(self.headers.get('Content-Length') or 0)
        try:
            body = json.loads(self.rfile.read(n) or b'{}')
        except ValueError:
            body = {}
        self._note(model=body.get('model'))
        if not self._auth():
            return self._json(401, {'type': 'error', 'error': {'type': 'authentication_error', 'message': 'bad key'}})
        if not self.path.startswith('/v1/messages'):
            return self._json(404, {'type': 'error', 'error': {'type': 'not_found_error', 'message': 'not found'}})
        if self.path.startswith('/v1/messages/count_tokens'):
            return self._json(200, {'input_tokens': 10})
        msg = {'id': 'msg_standin', 'type': 'message', 'role': 'assistant', 'model': body.get('model') or 'x',
               'content': [{'type': 'text', 'text': 'pong'}], 'stop_reason': 'end_turn', 'stop_sequence': None,
               'usage': {'input_tokens': 10, 'output_tokens': 1}}
        if not body.get('stream'):
            return self._json(200, msg)
        self.send_response(200)
        self.send_header('Content-Type', 'text/event-stream')
        self.end_headers()

        def ev(name, data):
            self.wfile.write(f'event: {name}\ndata: {json.dumps(data)}\n\n'.encode())
        ev('message_start', {'type': 'message_start', 'message': dict(msg, content=[], stop_reason=None,
                                                                      usage={'input_tokens': 10, 'output_tokens': 0})})
        ev('content_block_start', {'type': 'content_block_start', 'index': 0, 'content_block': {'type': 'text', 'text': ''}})
        ev('content_block_delta', {'type': 'content_block_delta', 'index': 0, 'delta': {'type': 'text_delta', 'text': 'pong'}})
        ev('content_block_stop', {'type': 'content_block_stop', 'index': 0})
        ev('message_delta', {'type': 'message_delta', 'delta': {'stop_reason': 'end_turn', 'stop_sequence': None},
                             'usage': {'output_tokens': 1}})
        ev('message_stop', {'type': 'message_stop'})
        self.wfile.flush()


ThreadingHTTPServer(('127.0.0.1', PORT), H).serve_forever()
