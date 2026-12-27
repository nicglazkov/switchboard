"""The models the New sheet and the flags drawer offer (GET /api/models), from what the machines' Claude Code says.

No API key is needed: each machine's agent reads its own `claude --help` (the aliases it names under --model), the
user's availableModels setting, and the model catalog Claude Code keeps and refreshes itself (what each alias points
at today, with its name), and every chat's transcript names the full model id it ran on. Aliases always pick the
newest model of their family, so the list is the aliases, each with its current version (from the newest catalog any
machine has, or the newest a chat ran on, whichever is newer), plus any family no alias covers. Once a machine sends
its catalog, the aliases are the ones Claude Code itself names (its help and the catalog's alias targets): a family
that ships later shows up, and one that is retired goes, with no change here. Before any machine has sent a catalog,
the built-in aliases stand in. Each model's effort levels and default effort come from the catalog too.

Codex accounts list their models the same way, from the machine's own Codex (app-server model/list), and API
endpoint accounts (Silk Compute) from their API's GET /models: see account_view. Antigravity's are what its own
`agy models` listed, and OpenCode's what `opencode models` did: see acp_view.

A row carries `about`, what that model is good and bad at (model_notes.json, docs/model-notes.md), only when there
is a note for exactly the model the row stands for."""

import datetime
import json
import re
from pathlib import Path

from flags import MODEL_ALIASES, MODEL_ID_RE, REPORTED_MODEL_RE, CODEX_EFFORT_RE, model_word

# Stand-in only: the aliases the picker shows before any machine has sent Claude Code's model catalog, in its order.
BASE = MODEL_ALIASES
EFFORTS_STANDIN = ('low', 'medium', 'high', 'xhigh', 'max')  # likewise, for the effort levels
ALIAS_RE = re.compile(r'[a-z][a-z0-9]{1,23}')
EFFORT_RE = CODEX_EFFORT_RE
FALLBACK = [{'id': a, 'label': model_word(a), 'detail': ''} for a in BASE]


NOTE_ID_RE = re.compile(r'[a-z0-9][a-z0-9._-]{1,63}')
NOTE_DATE_RE = re.compile(r'\d{4}-\d\d-\d\d')
NOTE_TIME_RE = re.compile(r'\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ')
TOO_NEW = 'Too new to say'  # the whole note of a model nobody has tested enough yet
# no links, no markup, no quotes and no long dashes in a card's words
NOTE_NOT_PLAIN = re.compile('[<>*`_|\\[\\]{}"\u201c\u201d\u2013\u2014]|://|\\bwww\\.|\\b[\\w-]+\\.(?:com|net|org|ai|io|dev|app|co)\\b', re.I)


def _note_text(t, words, chars):
    """Plain short words for a card: no links, markup or line breaks."""
    return (isinstance(t, str) and bool(t.strip()) and len(t) <= chars and len(t.split()) <= words and t.isprintable()
            and not NOTE_NOT_PLAIN.search(t))


def good_notes(data):
    """The usable notes in a parsed notes file, as `about` sends them: {model id: {summary, strengths, weaknesses, checked,
    sources: [url]}}. A note with anything wrong is left out, and a file of the wrong shape gives none. It reads no files
    and knows no list of models, so a downloaded or generated file goes through the same checks."""
    notes = data.get('models') if isinstance(data, dict) else None
    out = {}
    for mid, n in (notes.items() if isinstance(notes, dict) else ()):
        if not (isinstance(mid, str) and NOTE_ID_RE.fullmatch(mid) and isinstance(n, dict)):
            continue
        summary, checked, sources = n.get('summary'), n.get('checked'), n.get('sources')
        sides = [n.get('strengths'), n.get('weaknesses')]
        young = summary == TOO_NEW and sides == [[], []] and isinstance(n.get('since'), str) and NOTE_DATE_RE.fullmatch(n['since'])
        if not (_note_text(summary, 15, 140) and isinstance(checked, str) and NOTE_DATE_RE.fullmatch(checked)
                and (young or all(isinstance(x, list) and least <= len(x) <= 4 and all(_note_text(p, 6, 60) for p in x)
                                  for x, least in zip(sides, (2, 1))))  # a short true note is better than none
                and isinstance(sources, list) and 1 <= len(sources) <= 40):
            continue
        urls = [s.get('url') if isinstance(s, dict) else None for s in sources]
        if not all(isinstance(u, str) and len(u) <= 300 and u.startswith('https://') and u.isprintable() and ' ' not in u for u in urls):
            continue
        out[mid] = {'summary': summary, 'strengths': list(sides[0]), 'weaknesses': list(sides[1]), 'checked': checked, 'sources': urls}
    return out


def notes_time(data):
    """When a parsed notes file was made, as seconds, or None when it doesn't say."""
    t = data.get('updated') if isinstance(data, dict) else None
    try:
        return datetime.datetime.fromisoformat(t[:-1] + '+00:00').timestamp() if isinstance(t, str) and NOTE_TIME_RE.fullmatch(t) else None
    except ValueError:
        return None


def held(data):
    """{model id: date} of the notes that were taken back, as far as it is readable."""
    h, out = data.get('held') if isinstance(data, dict) else None, {}
    for mid, day in (h.items() if isinstance(h, dict) else ()):
        if isinstance(mid, str) and NOTE_ID_RE.fullmatch(mid) and isinstance(day, str) and NOTE_DATE_RE.fullmatch(day):
            out[mid] = day
    return out


def merged(*files):
    """One notes file out of several, such as the published and the shipped one: for each model the note that was checked
    last. A note that was taken back in one file stays away in every other, until one that was checked later replaces it."""
    files = [(good_notes(d), held(d), d.get('updated') if notes_time(d) else '', d) for d in files if isinstance(d, dict)]
    out = {'updated': max([f[2] for f in files], default=''), 'models': {}, 'held': {}}
    for mid in dict.fromkeys(m for good, back, _, _ in files for m in [*good, *back]):
        last = max(back.get(mid, '') for _, back, _, _ in files)
        fits = [(good[mid]['checked'], made, i) for i, (good, back, made, _) in enumerate(files)
                if mid in good and (back.get(mid, '') == last or good[mid]['checked'] > last)]
        if fits:
            out['models'][mid] = files[max(fits)[2]][3]['models'][mid]
        if last and not (fits and max(fits)[0] > last):
            out['held'][mid] = last
    if not out['held']:
        del out['held']
    return out


def problems(data, now):
    """What is wrong with a parsed notes file that was downloaded or is about to be published, [] for nothing. Every note
    has to pass good_notes, name a source for each point, and the file has to say when it was made."""
    made, good, out = notes_time(data), good_notes(data), []
    if made is None or made > now + 2 * 86400:
        out.append('no usable "updated" time')
    ahead = datetime.datetime.fromtimestamp(now + 2 * 86400, datetime.timezone.utc).date().isoformat()

    def real(day):
        try:
            return day <= ahead and bool(datetime.date.fromisoformat(day))
        except ValueError:
            return False
    back = data.get('held', {}) if isinstance(data, dict) else {}
    if held(data) != back or not all(map(real, back.values())):
        out.append('no usable "held" list')
    if not good:
        out.append('no usable notes')
        return out
    for mid, n in data['models'].items():
        if mid not in good:
            out.append(f'{mid if NOTE_ID_RE.fullmatch(mid) else "a model"}: the note is not in the right form')
            continue
        if not real(n['checked']):
            out.append(f'{mid}: a date that is not there yet')
        points = {f's{i + 1}' for i in range(len(n['strengths']))} | {f'w{i + 1}' for i in range(len(n['weaknesses']))}
        named = [s.get('for') for s in n['sources']]
        if not all(isinstance(x, list) and all(isinstance(p, str) for p in x) for x in named) or {p for x in named for p in x} != points:
            out.append(f'{mid}: a point without a source, or a source without its point')
    return out


def _load_notes(path=Path(__file__).resolve().parent / 'model_notes.json'):
    try:
        return good_notes(json.loads(path.read_text(encoding='utf-8')))
    except (OSError, ValueError, RecursionError):
        return {}  # the picker works without them


NOTES = _load_notes()


def _about(mid):
    """{'about': note} for exactly this model id, else {}: a newer or unknown version has none."""
    note = NOTES.get(mid)
    return {'about': note} if note else {}


def _version(mid):
    x = MODEL_ID_RE.fullmatch(mid or '')
    return (x.group(1), (int(x.group(2)), int(x.group(3) or 0))) if x else (None, None)


def _allowed(alias, allowed):
    """availableModels lets an alias through when it names it, or names a model of its family."""
    return any(a == alias or a.startswith(f'claude-{alias}') or f'-{alias}-' in a for a in allowed)


def reported_aliases(machines):
    """The aliases the machines' Claude Code names in its help, beyond the known ones."""
    out = []
    for m in machines or []:
        info = m.get('models') if isinstance(m.get('models'), dict) else {}
        for a in info.get('aliases') or []:
            if isinstance(a, str) and ALIAS_RE.fullmatch(a) and a not in BASE and a != 'default' and a not in out:
                out.append(a)
    return out


def _efforts(v):
    return [e for e in v if isinstance(e, str) and EFFORT_RE.fullmatch(e)][:12] if isinstance(v, list) else []


def _catalog(machines):
    """The newest model catalog any machine reported: {'targets': {alias: id}, 'names': {id: name}, 'main': [ids],
    'efforts': {id: [levels]}, 'default_effort': {id: level}, 'family': {id: family}}."""
    best = None
    for m in machines or []:
        info = m.get('models') if isinstance(m.get('models'), dict) else {}
        c = info.get('catalog')
        if isinstance(c, dict) and isinstance(c.get('models'), list) and (not best or (c.get('fetched') or 0) > (best.get('fetched') or 0)):
            best = c
    if not best:
        return {'targets': {}, 'names': {}, 'descs': {}, 'main': [], 'all': [], 'efforts': {}, 'default_effort': {}, 'family': {}}
    rows = [x for x in best['models'] if isinstance(x, dict) and isinstance(x.get('id'), str) and REPORTED_MODEL_RE.fullmatch(x['id'])]
    t = best.get('targets') if isinstance(best.get('targets'), dict) else {}
    return {'targets': {a: i for a, i in t.items() if isinstance(a, str) and ALIAS_RE.fullmatch(a) and a != 'default'
                        and isinstance(i, str) and REPORTED_MODEL_RE.fullmatch(i)},
            'names': {x['id']: x['name'] for x in rows if isinstance(x.get('name'), str) and x['name']},
            'descs': {x['id']: x['desc'] for x in rows if isinstance(x.get('desc'), str) and x['desc']},
            'efforts': {x['id']: _efforts(x.get('efforts')) for x in rows if _efforts(x.get('efforts'))},
            'default_effort': {x['id']: x['default_effort'] for x in rows
                               if isinstance(x.get('default_effort'), str) and EFFORT_RE.fullmatch(x['default_effort'])},
            'family': {x['id']: x['family'] for x in rows if isinstance(x.get('family'), str) and ALIAS_RE.fullmatch(x['family'])},
            'main': [x['id'] for x in rows if x.get('main')], 'all': [x['id'] for x in rows]}


def _fam_of(mid, cat):
    """A model's family: from its id (claude-<family>-...), else what the catalog says."""
    return _version(mid)[0] or cat['family'].get(mid)


def reported_names(machines):
    """Every model name a machine's Claude Code reported: the aliases in its help, its catalog's aliases and ids,
    availableModels and its default model. A start may pass any of them to --model (flags.model_ok)."""
    out = set(reported_aliases(machines))
    for m in machines or []:
        info = m.get('models') if isinstance(m.get('models'), dict) else {}
        for a in info.get('aliases') or []:
            if isinstance(a, str) and ALIAS_RE.fullmatch(a):
                out.add(a)
        for a in (info.get('allowed') or []) + [info.get('default')]:
            if isinstance(a, str) and REPORTED_MODEL_RE.fullmatch(a[:-4] if a.endswith('[1m]') else a):
                out.add(a)
    cat = _catalog(machines)
    out |= set(cat['targets']) | set(cat['all'])
    return sorted(out)


def reported_efforts(machines):
    """The effort levels the newest catalog names for any model, in the stand-in's order first. [] before one."""
    seen = []
    for levels in _catalog(machines)['efforts'].values():
        for e in levels:
            if e not in seen:
                seen.append(e)
    return [e for e in EFFORTS_STANDIN if e in seen] + [e for e in seen if e not in EFFORTS_STANDIN]


def view(machines):
    """{ok, models: [{id, label, detail}], source: 'machines'|'fallback'} from the fleet snapshot's machines.
    `id` is what --model gets; `detail` names the newest version of that alias seen in the chats ("Opus 5.5")."""
    aliases, allowed_sets, newest = list(BASE), [], {}
    reported = False
    for m in machines or []:
        info = m.get('models') if isinstance(m.get('models'), dict) else None
        if info:
            reported = True
            if isinstance(info.get('allowed'), list) and info['allowed']:
                allowed_sets.append([a for a in info['allowed'] if isinstance(a, str)])
        for s in m.get('sessions') or []:
            mid = s.get('model') if isinstance(s.get('model'), str) and s.get('agent') not in ('antigravity', 'opencode', 'copilot') else ''  # (they have Claude models too, by names of their own)
            fam, ver = _version(mid)
            if fam and (fam not in newest or ver > newest[fam][0]):
                newest[fam] = (ver, re.sub(r'(-\d{8})?(-[a-z]+)?(\[1m\])?$', '', mid))
    cat = _catalog(machines)
    if cat['targets']:  # Claude Code's own aliases: those its help names, then those its catalog points somewhere
        helped = []
        for m in machines or []:
            info = m.get('models') if isinstance(m.get('models'), dict) else {}
            helped += [a for a in info.get('aliases') or [] if isinstance(a, str) and ALIAS_RE.fullmatch(a) and a != 'default']
        aliases = []
        for a in helped + list(cat['targets']):
            if a not in aliases:
                aliases.append(a)
    for a, mid in cat['targets'].items():  # what the alias points at today, even before any chat has run on it
        fam, ver = _version(mid)
        if fam == a and (fam not in newest or ver >= newest[fam][0]):
            newest[fam] = (ver, mid)
    for mid in cat['main']:  # a family the catalog offers that the targets do not cover yet
        fam, ver = _version(mid)
        if fam and fam not in cat['targets'] and (fam not in newest or ver > newest[fam][0]):
            newest[fam] = (ver, mid)
    if not cat['targets']:
        aliases += reported_aliases(machines)
    if allowed_sets:  # narrowed on every machine that narrows it: an alias none of them allows is left out
        aliases = [a for a in aliases if any(_allowed(a, al) for al in allowed_sets)] or aliases
    word = lambda mid: cat['names'].get(mid) or model_word(mid)  # noqa: E731

    def row(mid, label, detail, version):
        out = {'id': mid, 'label': label, 'detail': detail, 'description': cat['descs'].get(version, ''), 'version': version}
        if cat['efforts'].get(version):  # the levels this model takes and the one it starts at, as the catalog says
            out['efforts'] = cat['efforts'][version]
        if cat['default_effort'].get(version):
            out['default_effort'] = cat['default_effort'][version]
        # an alias gets the note of the model Claude Code says it stands for now, never of one guessed from the chats
        if mid == version or cat['targets'].get(mid) == version:
            out.update(_about(version))
        return out
    out = [row(a, model_word(a), word(newest[a][1]) if a in newest else '', newest[a][1] if a in newest else '') for a in aliases]
    for fam, (_, mid) in sorted(newest.items()):
        if fam not in aliases:  # a family no alias here covers: its own id
            out.append(row(mid, word(mid), '', mid))
    # every other version the catalog offers, pinned by its full id: the picker's collapsed "More models"
    shown = {m['id'] for m in out} | {m['version'] for m in out}
    fams = set(aliases) | set(newest)
    order = list(aliases) + sorted(fams - set(aliases))
    ids = sorted((mid for mid in cat['all'] if mid not in shown and _version(mid)[0] in fams),
                 key=lambda mid: (order.index(_version(mid)[0]), tuple(-n for n in _version(mid)[1])))
    more = [row(mid, word(mid), '', mid) for mid in ids][:40]
    # a model the catalog offers whose id does not read as claude-<family>-<version>: shown by its own name
    shown |= {m['id'] for m in more}
    more += [row(mid, word(mid), '', mid) for mid in cat['all'] if mid not in shown and not _version(mid)[0]][:40 - len(more)]
    return {'ok': True, 'models': out, 'more': more, 'efforts': reported_efforts(machines) or list(EFFORTS_STANDIN),
            'source': 'machines' if reported or newest else 'fallback'}


CODEX_EFFORTS_STANDIN = ('low', 'medium', 'high', 'xhigh')  # before any machine's Codex has listed its models


def _account_rows(machines, account=None, agent=None):
    """(machine account row) for the account asked for, or for every account of an agent."""
    for m in machines or []:
        for a in m.get('accounts') or []:
            if isinstance(a, dict) and ((account is not None and a.get('id') == account) or
                                        (account is None and agent is not None and a.get('agent') == agent)):
                yield a


def account_ids(machines, account):
    """The model ids an account's own agent or API lists (a Codex account, or Silk Compute's GET /models), as any
    machine that has the account reported."""
    out = []
    for a in _account_rows(machines, account):
        for x in a.get('models') or []:
            if isinstance(x, dict) and isinstance(x.get('id'), str) and x['id'] not in out:
                out.append(x['id'])
    return out


def account_efforts(machines, account=None, agent=None):
    """The effort levels the models of an account (or of every account of an agent) take, as their agent listed."""
    out = []
    for a in _account_rows(machines, account, agent):
        for x in a.get('models') or []:
            for e in _efforts(x.get('efforts') if isinstance(x, dict) else None):
                if e not in out:
                    out.append(e)
    return out


def codex_ids(machines):
    """Every model id any machine's Codex listed, for a Codex start that names no account."""
    out = []
    for a in _account_rows(machines, agent='codex'):
        for x in a.get('models') or []:
            if isinstance(x, dict) and isinstance(x.get('id'), str) and x['id'] not in out:
                out.append(x['id'])
    return out


def _rows(accts):
    rows = []
    for a in accts:
        for x in a.get('models') or []:
            if isinstance(x, dict) and isinstance(x.get('id'), str) and x['id'] not in [r['id'] for r in rows]:
                r = {'id': x['id'], 'label': x.get('label') or x['id'], 'detail': '',
                     'description': x.get('description') if isinstance(x.get('description'), str) else '', 'version': x['id']}
                if _efforts(x.get('efforts')):
                    r['efforts'] = _efforts(x.get('efforts'))
                if isinstance(x.get('default_effort'), str) and EFFORT_RE.fullmatch(x['default_effort']):
                    r['default_effort'] = x['default_effort']
                if x.get('default') is True:
                    r['default'] = True
                rows.append(r)
    return rows


def codex_view(machines, account=None):
    """The picker for Codex: the models the machine's own Codex lists (app-server model/list), with each one's
    effort levels and default effort. Before any machine has listed them: no models (Codex then runs its own default)
    and the stand-in levels."""
    accts = list(_account_rows(machines, account) if account else _account_rows(machines, agent='codex'))
    rows = [dict(r, **_about(r['id'])) for r in _rows(accts)]
    efforts = []
    for r in rows:
        efforts += [e for e in r.get('efforts') or [] if e not in efforts]
    return {'ok': True, 'models': rows, 'more': [], 'efforts': efforts or list(CODEX_EFFORTS_STANDIN),
            'source': 'codex' if rows else 'fallback', 'agent': 'codex', **({'account': account} if account else {})}


AGY_EFFORT_RE = re.compile(r'(.+)-(low|medium|high|xhigh)$')


def acp_view(machines, agent):
    """The picker for Antigravity or OpenCode, in codex_view's shape: the models its program listed on the machines. agy names one
    model once per effort level (gemini-4-neon-high, "Gemini Neon (High)"); those are one row here, with its efforts,
    and `id`-`effort` is the name agy takes. OpenCode's have
    no efforts to pick. Before any machine has listed them: no models, and no list is made up."""
    rows = {}
    for m in machines or []:
        d = m.get(agent)
        for x in (d.get('models') if isinstance(d, dict) else None) or []:
            mid, label = x['id'], x['label']
            effort = AGY_EFFORT_RE.fullmatch(mid) if agent == 'antigravity' else None
            if effort:
                mid, label = effort.group(1), re.sub(r'\s*\((Low|Medium|High|XHigh)\)$', '', label)
            r = rows.setdefault(mid, {'id': mid, 'label': label, 'detail': '', 'description': '', 'version': mid, **_about(mid)})
            if effort and effort.group(2) not in r.setdefault('efforts', []):
                r['efforts'].append(effort.group(2))
    for r in rows.values():
        if r.get('efforts'):
            r['efforts'].sort(key=EFFORTS_STANDIN.index)
    return {'ok': True, 'models': list(rows.values()), 'more': [], 'efforts': [e for e in EFFORTS_STANDIN
            if any(e in r.get('efforts', ()) for r in rows.values())], 'source': agent if rows else 'fallback',
            'agent': agent}


def acp_pick(d, model, effort, agent, name):
    """The model and effort somebody picked for a chat of an ACP agent (name: as people read it), checked against what that program
    listed on one computer (d, clean_acp's answer): {'model', 'effort'?}. ValueError says what is wrong. The helper checks again (agent/sb.py AcpAgent.pick);
    without an effort agy picks one."""
    if not isinstance(model, str) or not isinstance(effort, (str, type(None))):
        raise ValueError('Choose a model before choosing an effort level.' if model is None else "The selected model or effort isn't available. Reload the model list and choose again.")
    rows = {r['id']: r.get('efforts') or [] for r in acp_view([{agent: d}], agent)['models']}
    full = AGY_EFFORT_RE.fullmatch(model) if agent == 'antigravity' else None
    if model not in rows and full and full.group(2) in rows.get(full.group(1), []) and effort in (None, '', full.group(2)):
        model, effort = full.groups()  # a whole name, as agy lists it
    if model not in rows:
        raise ValueError(f"{name} has no model {model[:60]} on that computer. It has {', '.join(list(rows)[:20])}{' and more' if len(rows) > 20 else ''}.")
    if effort and effort not in rows[model]:
        raise ValueError(f"{model} takes {' or '.join(rows[model])} as its effort." if rows[model] else f'{model} has no effort to pick.')
    return {'model': model, **({'effort': effort} if effort else {})}


def account_view(machines, account):
    """The picker for an account that is not on a Claude plan: a Codex account's models (codex_view), or an
    endpoint account's (Silk Compute) from its API, by the label the machine sent (derived from the id). In the same
    shape as view(). None for a plan account, which uses view()."""
    accts = list(_account_rows(machines, account))
    if any(a.get('agent') == 'codex' for a in accts):
        return codex_view(machines, account)
    if not any(a.get('metered') is True for a in accts):
        return None
    return {'ok': True, 'models': _rows(accts), 'more': [], 'source': 'account', 'account': account}


def context_limit(agent, model=None, account=None, machines=None):
    """Approximate context window (in tokens) of the target model, for estimating how much of it a summary or the
    whole chat fills. Conservative defaults when a catalog doesn't report a window."""
    mid = (model or '').strip().lower()
    if '[1m]' in mid or 'gemini' in mid:
        return 1_000_000
    if account and machines:
        for a in _account_rows(machines, account):
            if a.get('metered') is True:
                return 1_000_000  # Silk Compute / metered Claude endpoint (1M window)
            for row in a.get('models') or []:
                if isinstance(row, dict) and row.get('id') == model and isinstance(row.get('context_window'), int) and row['context_window'] >= 32_000:
                    return row['context_window']
    if agent == 'antigravity' and not mid:
        return 1_000_000  # Antigravity defaults to Gemini models (1M window)
    if 'gpt-4o' in mid or 'gpt-4-turbo' in mid:
        return 128_000
    return 200_000
