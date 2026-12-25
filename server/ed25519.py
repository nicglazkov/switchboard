"""Ed25519 signature checks (RFC 8032) in plain Python: whether an update's list was signed with the release key.

Why it is written out here: Python's own library has no Ed25519, and the server runs with nothing installed (es256.py
is here for the same reason). It only checks. It never sees a private key, so nothing in it has to be constant time.

It is as strict as the check in the apps (ed25519-dalek's verify_strict): a number that is not in its one proper form,
or a key or an R from the curve's small group, is refused. tests/test_ed25519.py runs the RFC's own test vectors."""
import base64, hashlib

P = 2 ** 255 - 19
L = 2 ** 252 + 27742317777372353535851937790883648493  # the order of the base point
D = -121665 * pow(121666, P - 2, P) % P
ROOT = pow(2, (P - 1) // 4, P)  # a square root of -1

# A point is (X, Y, Z, T) with x = X/Z, y = Y/Z, xy = T/Z (RFC 8032, 5.1.4).
ZERO = (0, 1, 1, 0)


def _add(p, q):
    a = (p[1] - p[0]) * (q[1] - q[0]) % P
    b = (p[1] + p[0]) * (q[1] + q[0]) % P
    c = 2 * p[3] * q[3] * D % P
    d = 2 * p[2] * q[2] % P
    e, f, g, h = b - a, d - c, d + c, b + a
    return e * f % P, g * h % P, f * g % P, e * h % P


def _mul(k, p):
    out = ZERO
    while k:
        if k & 1:
            out = _add(out, p)
        p = _add(p, p)
        k >>= 1
    return out


def _x(y, sign):
    """The x that goes with y and the sign bit, or None when there is none (5.1.3)."""
    u, v = (y * y - 1) % P, (D * y * y + 1) % P
    x = u * pow(v, 3, P) * pow(u * pow(v, 7, P), (P - 5) // 8, P) % P
    if (v * x * x - u) % P:
        x = x * ROOT % P
        if (v * x * x - u) % P:
            return None
    if x == 0 and sign:
        return None
    return P - x if x & 1 != sign else x


def _decode(b):
    """The point 32 bytes stand for, or None."""
    n = int.from_bytes(b, 'little')
    y, sign = n & (2 ** 255 - 1), n >> 255
    if len(b) != 32 or y >= P:
        return None
    x = _x(y, sign)
    return None if x is None else (x, y, 1, x * y % P)


def _encode(p):
    z = pow(p[2], P - 2, P)
    x, y = p[0] * z % P, p[1] * z % P
    return (y | (x & 1) << 255).to_bytes(32, 'little')


def _small(p):
    """Whether p is in the small group of order 8: a key there would match signatures nobody made."""
    x, y, z, _ = _mul(8, p)
    return x == 0 and y == z


_BY = 4 * pow(5, P - 2, P) % P
BASE = (_x(_BY, 0), _BY, 1, _x(_BY, 0) * _BY % P)


def verify(key, msg, sig):
    """True when `sig` (64 bytes) is the signature of `msg` by the public key `key` (32 bytes)."""
    if len(key) != 32 or len(sig) != 64:
        return False
    a, r, s = _decode(key), _decode(sig[:32]), int.from_bytes(sig[32:], 'little')
    if a is None or r is None or s >= L or _small(a) or _small(r):
        return False
    k = int.from_bytes(hashlib.sha512(sig[:32] + key + msg).digest(), 'little') % L
    minus_a = (P - a[0], a[1], 1, P - a[3])
    return _encode(_add(_mul(s, BASE), _mul(k, minus_a))) == sig[:32]


def verify_b64(key, msg, sig):
    """The same with the key and the signature in base64, as update-key.sh and latest.json.sig have them."""
    try:
        return verify(base64.b64decode(key.strip(), validate=True), msg, base64.b64decode(sig.strip(), validate=True))
    except (ValueError, AttributeError, TypeError):
        return False
