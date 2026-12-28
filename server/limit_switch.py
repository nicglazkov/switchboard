"""Switch account at a plan limit (#167).

When a chat stops at a plan limit, offers the person's other signed-in accounts on that computer with
their current limits, reset times, and what the move costs. Switching only happens after an explicit
user confirmation (`confirmed: true`) and never automatically: there is no setting that switches
accounts by itself. Uses Switchboard's model-free handover (`chat.md` + local note), so it works even
when the old account is already at 100% limit and can no longer call its model.
"""
import fleet as fleet_mod
from fleet import ACCOUNT_DEFAULT


def _num(v):
    return isinstance(v, (int, float)) and not isinstance(v, bool)


def _limit_hit_now(pct, reset, now):
    return _num(pct) and pct >= 100 and (reset is None or not _num(reset) or reset > now)


class LimitSwitch:
    """Server routes for GET/POST /api/limit-switch."""

    def __init__(self, app, http_error):
        self.app, self.HttpError = app, http_error

    def _same(self, s, agent, account):
        was = s.get('agent') or 'claude'
        mine = s.get('account') or ACCOUNT_DEFAULT
        if agent in fleet_mod.ACP:
            return agent == was
        return agent == was and (account is None or account == mine)

    def _candidate_row(self, snap, m, a, was, now):
        aid = a.get('id') or ACCOUNT_DEFAULT
        agent = a.get('agent') or 'claude'
        metered = bool(a.get('metered'))
        lim = {} if metered else (self.app.fleet.limits(now, snap, account=aid) or a.get('limits') or {})
        five = lim.get('five_hour') if _num(lim.get('five_hour')) else None
        five_reset = lim.get('five_hour_reset') if _num(lim.get('five_hour_reset')) else None
        week = lim.get('seven_day') if _num(lim.get('seven_day')) else None
        week_reset = lim.get('seven_day_reset') if _num(lim.get('seven_day_reset')) else None
        bal = a.get('balance') if isinstance(a.get('balance'), dict) else {}
        credits = bal.get('credits') if _num(bal.get('credits')) else None
        plan_used = bal.get('plan_used') if _num(bal.get('plan_used')) else None
        plan_reset = bal.get('plan_reset') if _num(bal.get('plan_reset')) else None
        at_lim = False if metered else (_limit_hit_now(five, five_reset, now) or _limit_hit_now(week, week_reset, now))

        why = None
        if a.get('installed') is False:
            why = 'Not installed on this computer.'
        elif a.get('signed_in') is False or a.get('method') == 'none':
            why = 'Signed out on this computer.'
        elif a.get('key_ok') is False:
            why = 'API key was rejected.'
        elif a.get('auth') == 'api_key' and a.get('has_key') is False:
            why = 'No API key saved.'
        elif at_lim:
            why = 'This account is also at its limit right now.'

        same_provider = agent == was
        if metered:
            cost_note = 'Starts a new chat. Uses API credits.'
        elif same_provider:
            cost_note = "Starts a new chat on this account. Uses this plan's tokens."
        else:
            cost_note = "Hands the chat over to another agent. Uses this plan's tokens."

        return {
            'id': aid,
            'name': a.get('name') or ('Default' if aid == ACCOUNT_DEFAULT else aid),
            'agent': agent,
            'auth': a.get('auth') or ('api_key' if metered else 'plan'),
            'same_provider': same_provider,
            'metered': metered,
            'five_pct': five,
            'five_reset': five_reset,
            'week_pct': week,
            'week_reset': week_reset,
            'credits': credits,
            'plan_used': plan_used,
            'plan_reset': plan_reset,
            'at_limit': at_lim,
            'available': why is None,
            'why': why,
            'cost_note': cost_note,
        }

    def options(self, machine, sid):
        """GET /api/limit-switch?machine=<m>&sid=<sid>: other accounts on that computer with limits and cost."""
        name = self.app._machine({'machine': machine})
        if not isinstance(sid, str) or not sid:
            raise self.HttpError(400, 'bad session id')
        _, s = self.app._session(name, sid, look=True)
        now = self.app.clock()
        snap = self.app.fleet.snapshot()['machines']
        m = next((x for x in snap if x.get('name') == name), None) or {}
        features = m.get('features') or []
        can_switch = 'handover' in features
        was = s.get('agent') or 'claude'
        mine = s.get('account') or ACCOUNT_DEFAULT
        stop = self.app.feat.later.carry.stop_of(name, s, now) if hasattr(self.app, 'feat') and hasattr(self.app.feat, 'later') else None

        # Codex sign-ins are local. A matching id elsewhere can even belong to another provider.
        claude = [dict(peer, accounts=[a for a in peer.get('accounts') or []
                                        if isinstance(a, dict) and a.get('agent') != 'codex']) for peer in snap]
        candidates = []
        seen = set()
        for a in m.get('accounts') or []:
            if not isinstance(a, dict):
                continue
            aid = a.get('id') or ACCOUNT_DEFAULT
            agent = a.get('agent') or 'claude'
            if agent == was and aid == mine:
                continue
            key = (agent, aid)
            if key in seen:
                continue
            seen.add(key)
            candidates.append(self._candidate_row([m] if agent == 'codex' else claude, m, a, was, now))

        prefs = self.app.prefs() if hasattr(self.app, 'prefs') else {}
        for agent in fleet_mod.ACP:
            if agent == was or not prefs.get(agent):
                continue
            info = m.get(agent)
            if not isinstance(info, dict) or info.get('state') != 'ok':
                continue
            signed = info.get('signed_in')
            why = 'Signed out on this computer.' if signed is False else None
            candidates.append({
                'id': agent,
                'name': {'antigravity': 'Antigravity', 'opencode': 'OpenCode', 'copilot': 'GitHub Copilot'}.get(agent, agent),
                'agent': agent,
                'auth': 'plan',
                'same_provider': False,
                'metered': False,
                'five_pct': None,
                'five_reset': None,
                'week_pct': None,
                'week_reset': None,
                'credits': None,
                'plan_used': None,
                'plan_reset': None,
                'at_limit': False,
                'available': why is None,
                'why': why,
                'cost_note': 'Hands the chat over to another agent.',
            })

        candidates.sort(key=lambda c: (
            not c['available'],
            not c['same_provider'],
            c['week_pct'] if _num(c['week_pct']) else 999.0,
            c['five_pct'] if _num(c['five_pct']) else 999.0,
            c['name'].lower(),
        ))

        return {
            'ok': True,
            'machine': name,
            'label': self.app._label(name),
            'sid': sid,
            'current_agent': was,
            'current_account': mine,
            'can_switch': can_switch,
            'at_limit': bool(stop or s.get('limit_hit')),
            'candidates': candidates,
        }

    def post(self, body, origin='web', peer=None):
        """POST /api/limit-switch {op: 'options' | 'preview' | 'confirm', ...}."""
        if not isinstance(body, dict):
            raise self.HttpError(400, 'bad request')
        if body.get('auto') is True:
            raise self.HttpError(400, 'Automatic account switching is not supported. Every switch must be confirmed.')
        op = body.get('op')
        if op == 'options':
            return self.options(body.get('machine'), body.get('sid'))
        if op not in ('preview', 'confirm'):
            raise self.HttpError(400, 'unknown limit-switch action')
        if op == 'confirm' and body.get('confirmed') is not True:
            raise self.HttpError(400, 'Explicit confirmation is required before switching accounts.')

        name = self.app._machine(body)
        sid = body.get('sid')
        if not isinstance(sid, str) or not sid:
            raise self.HttpError(400, 'bad session id')
        _, s = self.app._session(name, sid, look=True)
        agent = body.get('agent') or (s.get('agent') or 'claude')
        account = body.get('account') or None
        if self._same(s, agent, account):
            raise self.HttpError(400, 'Pick a different account from the one this chat already runs on.')

        req = {
            'machine': name,
            'sid': sid,
            'agent': agent,
            **({'account': account} if account else {}),
            **({'model': body['model']} if body.get('model') else {}),
            **({'effort': body['effort']} if body.get('effort') else {}),
            **({'mode': body['mode']} if body.get('mode') is not None else {}),
            **({'trust': True} if body.get('trust') is True else {}),
        }
        if op == 'preview':
            req['preview'] = True
            return self.app.handover(req, origin, peer)

        self.app._by_person(origin)
        options = self.options(name, sid)
        want_id = agent if agent in fleet_mod.ACP else (account or ACCOUNT_DEFAULT)
        choice = next((c for c in options['candidates'] if c['agent'] == agent
                       and c['id'] == want_id), None)
        if not options['can_switch'] or not choice or not choice['available']:
            raise self.HttpError(409, 'This account is no longer available. Check the list again.')
        # Confirmed manual switch: uses handover (model-free local transcript + note), never calls the exhausted account.
        req['say'] = body.get('say') if isinstance(body.get('say'), str) and body['say'].strip() else 'Carry on where you left off.'
        if body.get('note') is not None:
            req['note'] = body['note']
        if body.get('when') in ('idle', 'now'):
            req['when'] = body['when']
        return self.app.handover(req, origin, peer)
