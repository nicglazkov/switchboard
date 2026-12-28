"""One POST with the web client that is part of Windows (WinHTTP). Apple takes notifications over HTTP/2 only, and the
curl that comes with Windows can't do that (apns.py uses it everywhere else). It runs inside this program, so nothing of
a request shows in the list of processes. Certificates are checked against Windows' own list."""
import ctypes, time, urllib.parse

OLD = "This version of Windows can't send notifications to an iPhone. It needs Windows 10 version 1607 or newer."
HTTP2_SESSION, OFF, CERT = 133, 63, 47  # WINHTTP_OPTION_ENABLE_HTTP_PROTOCOL, _DISABLE_FEATURE, _CLIENT_CERT_CONTEXT
WORDS = {12002: 'it took too long', 12007: 'the address was not found', 12029: 'no connection', 12030: 'the connection was lost',
         12152: 'an answer that makes no sense', 12175: 'a secure connection could not be made'}
LIMIT_S = 20  # for a whole request, as curl has: Windows' own limits are for one step or one read
ANSWER_MAX = 1 << 16
_lib = None


class Failed(OSError):
    """Only Windows' error number and our words for it: never a header, an address or a body."""


def _load():
    global _lib
    if _lib is None:
        from ctypes import wintypes as w
        d, h, p = ctypes.WinDLL('winhttp', use_last_error=True), ctypes.c_void_p, ctypes.c_void_p
        for name, back, takes in (
                ('WinHttpOpen', h, (w.LPCWSTR, w.DWORD, w.LPCWSTR, w.LPCWSTR, w.DWORD)),
                ('WinHttpSetOption', w.BOOL, (h, w.DWORD, p, w.DWORD)),
                ('WinHttpSetTimeouts', w.BOOL, (h, ctypes.c_int, ctypes.c_int, ctypes.c_int, ctypes.c_int)),
                ('WinHttpConnect', h, (h, w.LPCWSTR, w.WORD, w.DWORD)),
                ('WinHttpOpenRequest', h, (h, w.LPCWSTR, w.LPCWSTR, w.LPCWSTR, w.LPCWSTR, p, w.DWORD)),
                ('WinHttpSendRequest', w.BOOL, (h, w.LPCWSTR, w.DWORD, p, w.DWORD, w.DWORD, p)),
                ('WinHttpReceiveResponse', w.BOOL, (h, p)),
                ('WinHttpQueryHeaders', w.BOOL, (h, w.DWORD, w.LPCWSTR, p, p, p)),
                ('WinHttpReadData', w.BOOL, (h, p, w.DWORD, p)),
                ('WinHttpCloseHandle', w.BOOL, (h,))):
            f = getattr(d, name)
            f.restype, f.argtypes = back, takes
        _lib = d
    return _lib


def _ok(got):
    if not got:
        n = ctypes.get_last_error()
        raise Failed(n, WORDS.get(n, f'Windows error {n}'))
    return got


def _option(d, h, option, value):
    v = ctypes.c_uint32(value)
    return d.WinHttpSetOption(h, option, ctypes.byref(v), 4)


def _session(d):
    s = _ok(d.WinHttpOpen('Switchboard', 4, None, None, 0))  # 4: the proxy this computer uses, if any
    if not _option(d, s, HTTP2_SESSION, 1):
        d.WinHttpCloseHandle(s)
        raise Failed(0, OLD)
    return s


def problem():
    """Why this Windows can't send, in words, or None."""
    try:
        d = _load()
        d.WinHttpCloseHandle(_session(d))
    except Failed as e:
        return OLD if e.strerror == OLD else None  # (anything else may pass: each push says what went wrong)
    return None


def post(url, heads, body):
    """(HTTP status, answer) for a POST. heads: 'name: value' each. Raises Failed when there was no answer."""
    if any(c in h for h in heads for c in '\r\n\0'):
        raise ValueError('a header has a line break')
    u, d, open_, end = urllib.parse.urlsplit(url), _load(), [], time.monotonic() + LIMIT_S

    def keep(h):
        open_.append(_ok(h))
        return h

    def in_time():
        if time.monotonic() >= end:
            raise Failed(12002, WORDS[12002])
    try:
        s = keep(_session(d))
        _ok(d.WinHttpSetTimeouts(s, 5000, 5000, 5000, 10000))  # to look the name up, connect, send, get an answer
        tls = u.scheme == 'https'
        c = keep(d.WinHttpConnect(s, u.hostname, u.port or (443 if tls else 80), 0))
        target = (u.path or '/') + (f'?{u.query}' if u.query else '')
        r = keep(d.WinHttpOpenRequest(c, 'POST', target, None, None, None, 0x800000 if tls else 0))  # WINHTTP_FLAG_SECURE
        _ok(_option(d, r, OFF, 1 | 2 | 4))  # no cookies, no going on to another address with our token, no sign-in
        if tls:  # Apple's server asks for a certificate of ours but doesn't need one, and Windows stops with 12044 unless told
            _ok(d.WinHttpSetOption(r, CERT, None, 0))
        _ok(d.WinHttpSendRequest(r, '\r\n'.join(heads), 0xFFFFFFFF, body, len(body), len(body), None))
        in_time()
        _ok(d.WinHttpReceiveResponse(r, None))
        status, size = ctypes.c_uint32(), ctypes.c_uint32(4)
        _ok(d.WinHttpQueryHeaders(r, 19 | 0x20000000, None, ctypes.byref(status), ctypes.byref(size), None))  # the status, as a number
        answer, part, got = b'', ctypes.create_string_buffer(8192), ctypes.c_uint32()
        while len(answer) < ANSWER_MAX:
            in_time()
            _ok(d.WinHttpReadData(r, part, len(part), ctypes.byref(got)))
            if not got.value:
                break
            answer += part.raw[:got.value]
        return status.value, answer.decode('utf-8', 'replace')
    finally:
        for h in reversed(open_):
            d.WinHttpCloseHandle(h)
