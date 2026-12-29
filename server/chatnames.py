"""What a chat may be called: one rule for the server, the helper (agent/sb.py has the same code, since it is one file) and
the apps (sb-core names.rs). tests/fixtures/chat_names.json is checked against all of them. Change them together."""
import re, unicodedata

# A name may hold anything a person can see, in any language. Refused: line breaks and other controls, characters
# that show nothing, and the marks that turn the direction of text around (a name could be made to read as another).
# The two joiners stay, since Persian and many emoji need them, and so do the letters a flag emoji is spelled with.
NAME_HIDDEN_RE = re.compile('[\x00-\x1f\x7f-\x9f\u00ad\u034f\u061c\u115f\u1160\u17b4\u17b5\u180e\u200b\u200e\u200f\u2028-\u202e\u2060-\u206f\u3164\ufeff'
                            '\uffa0\ufff9-\ufffb\ufffe\uffff\ud800-\udfff\U000e0000-\U000e007f]')
NAME_FLAG_RE = re.compile('\U0001f3f4[\U000e0020-\U000e007e]+\U000e007f')
NAME_INCB_LINKERS = '\u094d\u09cd\u0acd\u0b4d\u0c4d\u0d4d\u1039\u17d2\u1a60\u1b44\u1bab\ua9c0\uaaf6\U00010a3f\U00011133\U000113d0\U0001193e\U00011a47\U00011a99\U00011f42'
# UAX #29 excludes these Myanmar/Tai Tham/Ahom Mc marks from SpacingMark (so they start their own grapheme cluster).
NAME_NOT_JOIN = frozenset('\u102b\u102c\u1038\u1062\u1063\u1064\u1067\u1068\u1069\u106a\u106b\u106c\u106d\u1083'
                          '\u1087\u1088\u1089\u108a\u108b\u108c\u108f\u109a\u109b\u109c\u1a61\u1a63\u1a64\uaa7b\uaa7d'
                          '\U00011720\U00011721')
NAME_OLD_RE = re.compile(r"[A-Za-z0-9 ._,:'+#-]{1,64}")
NAME_ERRORS = {'empty': 'Type a name with at least one letter, number or symbol.',
               'space': "A chat name can't start or end with a space.",
               'hidden': "A chat name can't have line breaks or hidden characters.",
               'long': 'A chat name can have up to 64 characters.'}
NOT_FOLLOWED = ' (status not followed)'  # legacy suffix older apps may still send back on rename


def old_name_ok(name):
    """Whether an older helper (without the 'any_name' feature) accepts this name."""
    return isinstance(name, str) and bool(NAME_OLD_RE.fullmatch(name))


def titled_for_apps(snap):
    """Apps now read `status_note` directly (#513), so titles stay plain."""
    return snap


def name_letters(s):
    """The characters of a text as people count them: an accent, a skin tone or a joined emoji is part of one."""
    out, prev = [], ''
    for c in unicodedata.normalize('NFC', s):
        o, cat = ord(c), unicodedata.category(c)
        flag = 0x1f1e6 <= o <= 0x1f1ff
        if out and ((cat in ('Mn', 'Me', 'Mc') and c not in NAME_NOT_JOIN) or c in '\u200c\u200d\u0e33\u0eb3\uff9e\uff9f' or 0x1f3fb <= o <= 0x1f3ff or 0xe0020 <= o <= 0xe007f
                    or prev == '\u200d' and cat in ('So', 'Cn')
                    or flag and len(out[-1]) == 1 and 0x1f1e6 <= ord(out[-1]) <= 0x1f1ff
                    or cat == 'Lo' and (prev in NAME_INCB_LINKERS  # A conjunct may include a joiner after the linker.
                                        or prev == '\u200d' and len(out[-1]) >= 2 and out[-1][-2] in NAME_INCB_LINKERS)):
            out[-1] += c
        else:
            out.append(c)
        prev = c
    return out


def name_wrong(name):
    """Why a chat cannot have this name (a key of NAME_ERRORS), or None."""
    shown = NAME_FLAG_RE.sub('x', name)
    if not re.sub('[\u034f\u200c\u200d\u2800\ufe00-\ufe0f\U000e0100-\U000e01ef\\s]', '', shown):
        return 'empty'
    letters = name_letters(name)
    if NAME_HIDDEN_RE.search(shown) or any(len(x) > 16 for x in letters):
        return 'hidden'
    if name != name.strip():
        return 'space'
    return 'long' if len(letters) > 64 else None


def name_clean(s, room=None):
    """Text made into a name: what is refused becomes a space, spaces are squeezed, and it is cut at a word (or, in a
    language without spaces, between two characters) to fit `room`."""
    t = re.sub(f'{NAME_FLAG_RE.pattern}|{NAME_HIDDEN_RE.pattern}', lambda m: m.group(0) if 1 < len(m.group(0)) <= 16 else ' ', s or '')
    letters = [x[:16] for x in name_letters(' '.join(t.split()))]
    if room is not None and len(letters) > room:
        cut = letters[:room + 1]
        at = max((i for i, c in enumerate(cut) if c == ' '), default=0)
        letters = list(''.join(cut[:at if at > room // 2 else room]).rstrip(' .,:-'))
    return ''.join(letters)
