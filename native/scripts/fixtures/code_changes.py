"""Made-up code changes and pull requests for fixture-server.py (SB_FIXTURE_CHANGES, words separated by commas):
pr (an open pull request), new (none yet: the form), behind | nopush (the branch isn't all on GitHub), shared (two other
chats in the folder), big (a huge diff), none (not a project). The shapes are server/changes.py's."""
CODE = '''def total(cart, code=None):
    """What the cart costs, in cents."""
    lines = [line for line in cart.lines if line.count]
    price = sum(line.count * line.price for line in lines)
    if code:
        price -= discount(price, code)
    return max(price, 0)'''.split('\n')


def _patch():
    rows = [['c', n, n, t] for n, t in enumerate(['import math', '', 'from shop.codes import CODES', '', ''], 1)]
    rows += [['c', 6, 6, CODE[0]], ['c', 7, 7, CODE[1]], ['d', 8, 0, '    price = 0'], ['d', 9, 0, '    for line in cart.lines:'],
             ['d', 10, 0, '        price += line.count * line.price']]
    rows += [['a', 0, 8 + i, t] for i, t in enumerate(CODE[2:4])]
    rows += [['c', 11 + i, 10 + i, t] for i, t in enumerate(CODE[4:])]
    rows += [['gap', 0, 0, ''], ['c', 41, 40, 'def discount(price, code):'], ['d', 42, 0, '    return price * CODES[code] / 100'],
             ['a', 0, 41, '    # Cents only, and never more than the cart costs. An old code that is gone counts as none.'],
             ['a', 0, 42, '    return min(price, math.floor(price * CODES.get(code, 0) / 100))']]
    return rows


FILES = [{'path': 'shop/cart.py', 'state': 'changed', 'add': 4, 'del': 4, 'uncommitted': True},
         {'path': 'shop/codes.py', 'state': 'changed', 'add': 12, 'del': 0},
         {'path': 'tests/test_cart.py', 'state': 'new', 'add': 38, 'del': 0, 'uncommitted': True},
         {'path': 'web/checkout/summary.tsx', 'old': 'web/checkout/total.tsx', 'state': 'renamed', 'add': 9, 'del': 21},
         {'path': 'web/img/cart.png', 'state': 'new', 'binary': True},
         {'path': '.env.local', 'state': 'new', 'secret': True},
         {'path': 'docs/old-prices.md', 'state': 'deleted', 'add': 0, 'del': 57}]
SHARED = [{'sid': '0d000001-0000-4000-8000-000000000001', 'title': 'New icons', 'status': 'idle'}, {'hidden': True}]
PR = {'number': 412, 'url': 'https://github.com/ada/shop/pull/412', 'title': 'Round discounts down to whole cents', 'state': 'open',
      'draft': False, 'review': 'needed', 'conflicts': False, 'base': 'main', 'updated': None,
      'checks': {'state': 'failed', 'passed': 6, 'failed': 1, 'running': 1, 'skipped': 1, 'items': [
          {'name': 'Tests (Windows)', 'group': 'CI', 'state': 'failed', 'url': 'https://github.com/ada/shop/actions/runs/1'},
          {'name': 'Tests (Mac)', 'group': 'CI', 'state': 'running', 'url': 'https://github.com/ada/shop/actions/runs/2'},
          {'name': 'Tests (Linux)', 'group': 'CI', 'state': 'passed', 'url': 'https://github.com/ada/shop/actions/runs/3'}]}}


class Changes:
    def __init__(self, words):
        self.on = {w for w in words.split(',') if w}
        self.opened = None

    def row(self):
        return {'branch': 'fix/cart-rounding', **({'shared': 2} if 'shared' in self.on else {})}

    def get(self, p, q):
        if p.startswith('/api/pr/'):
            return self.pull()
        if p.endswith('/file'):
            return self.file((q.get('path') or [''])[0])
        if 'none' in self.on:
            return {'ok': True, 'repo': False, 'why': 'none', 'text': "This chat isn't in a project with history."}
        files = FILES
        if (q.get('scope') or ['all'])[0] == 'uncommitted':
            files = [f for f in FILES if f.get('uncommitted')]
        if 'big' in self.on:
            files = files + [{'path': f'data/prices/{i:03}.json', 'state': 'changed', 'add': 5200, 'del': 4100} for i in range(293)]
        return {'ok': True, 'repo': True, 'shown': '~/code/shop', 'branch': 'fix/cart-rounding', 'head': 'c' * 40, 'base': 'main',
                'files': files, 'count': len(files), 'more': 'big' in self.on, 'add': sum(f.get('add', 0) for f in files),
                'del': sum(f.get('del', 0) for f in files), 'uncommitted': 2, 'commits': [], 'notes': [],
                'shared': SHARED if 'shared' in self.on else []}

    def file(self, path):
        f = next((f for f in FILES if f['path'] == path), None)
        out = {'ok': True, 'path': path, 'state': 'changed', 'patch': _patch(), 'add': 4, 'del': 4, 'left': 0}
        if f is None:  # one of the huge ones
            rows = [r for i in range(1, 1501) for r in (['d', i, 0, f'  "item-{i}": {i * 7},'], ['a', 0, i, f'  "item-{i}": {i * 7 + 1},'])]
            return dict(out, patch=rows, add=5200, left=6300, **{'del': 4100})
        out['state'] = f['state']
        if f.get('binary') or f.get('secret'):
            return dict(out, patch=[], add=0, size=48211, **{'del': 0, **{k: True for k in ('binary', 'secret') if f.get(k)}})
        if f['state'] == 'new':
            rows = [['a', 0, i, t] for i, t in enumerate(['from shop.cart import total', '', '', *[f'def test_{w}(cart):\n'.strip() for w in
                                                          ('empty', 'one_line', 'code_that_is_gone')]], 1)]
            return dict(out, patch=rows, add=len(rows), **{'del': 0})
        return dict(out, **({'old': f['old']} if f.get('old') else {}))

    def pull(self):
        out = {'ok': True, 'repo': True, 'checkout': 'x', 'branch': 'fix/cart-rounding', 'github': 'ada/shop', 'from': 'ada/shop:fix/cart-rounding',
               'outside': False, 'base': 'main', 'default': False, 'head': 'c' * 40, 'sent': 'c' * 40, 'gh': 'ok', 'pushed': 'yes',
               'title': 'Round discounts down to whole cents', 'pr': PR if 'pr' in self.on else self.opened}
        if not out['pr']:
            out.update(account='ada', confirm='This opens a pull request in ada/shop from the branch fix/cart-rounding, under the GitHub name ada.')
            if 'nopush' in self.on:
                out.update(sent=None, pushed='no')
            if 'behind' in self.on:
                out.update(sent='b' * 40, pushed='behind')
        return out

    def post(self, body):
        if 'nopush' in self.on or 'behind' in self.on and body.get('partial') is not True:
            return {'ok': False, 'need': 'push', 'pushed': 'no', 'error': "This branch isn't on GitHub yet. Ask the chat to push it."}, 409
        self.opened = dict(PR, title=body.get('title'), draft=body.get('draft') is True, review='none',
                           checks={'state': 'none', 'passed': 0, 'failed': 0, 'running': 0, 'skipped': 0, 'items': []})
        return {'ok': True, 'opened': True, 'existed': False, 'pr': self.opened}, 200
