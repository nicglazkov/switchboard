"""Private desktop review. Supply a disposable fixture URL and two live fixture chat keys."""
import argparse
import html
import os
from pathlib import Path
import re
import subprocess
from urllib.parse import quote

HERE = Path(__file__).resolve().parent
SIZES = ('900x600', '1280x800', '1440x900')
THEMES = ('graphite-light', 'graphite-dark', 'harbor-light', 'harbor-dark')
SETTINGS = 'appearance projects terminal new context machines devices connections library shared notifications chrome budget updates server privacy'.split()


def groups(claude, codex):
    for key in (claude, codex):
        if not re.fullmatch(r'[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+', key):
            raise ValueError('Use fixture computer/chat-id pairs.')
    if claude == codex:
        raise ValueError('Choose two different fixture chats.')
    pairs = [
        ('Claude Code', 'formatted='+claude, 'grid='+claude),
        ('Codex', 'formatted='+codex, 'grid='+codex),
        ('New chat', 'new', 'more'), ('First message', 'quick', 'msg=@long'),
        ('New terminal', 'addterm', 'palette=terminal'),
        ('Provider', 'switcher', 'model=more'), ('Folder and computer', 'choose', 'auto'),
        ('Commands', 'palette', 'chats'), ('Chat actions', 'inspector='+claude, 'menu='+claude),
        ('Find', 'history', 'said=test'),
    ]
    yield 'Workspace', pairs
    yield 'Work', [
        ('Board', '', 'projects'), ('Connection', 'offline', 'activity'),
        ('Files', 'changes', 'shared'), ('Delegation', 'subs-list', 'sent'),
        ('Tasks', 'job', 'waiting'), ('Plan', 'plan', 'limit-switch'),
        ('Questions', 'foryou', 'busy'), ('Continue', 'continue', 'flags'),
        ('Setup', 'prep', 'agents=pick'), ('Version', 'about', 'update=open')]
    rows = [('Settings', 'settings='+a, 'settings='+b) for a, b in zip(SETTINGS[::2], SETTINGS[1::2])]
    yield 'Preferences', rows + [('Accounts', 'accounts', 'accounts=add/1'), ('Tools', 'pick', 'chrome=set')]


TEXT_SIZES = (100, 115, 130, 150)


def plan(keys, sizes, themes, text_size=100):
    if text_size not in TEXT_SIZES:
        raise ValueError('Choose a supported text size.')
    suffix = '' if text_size == 100 else f'-text{text_size}'
    for size in sizes:
        for theme in themes:
            for section, rows in groups(*keys):
                for start in (0, 5):
                    for side in (1, 2):
                        for i in range(start, start+5):
                            title, a, b = rows[i]
                            state = (a, b)[side-1]
                            name = f'{section}-{size}-{theme}-{i}-{side}{suffix}'
                            yield section, size, theme, name, state, title, 'AB'[side-1]


def gallery(folder, frames, before=None):
    pages = {}
    missing = []
    for section, size, theme, name, state, title, side in frames:
        path = folder / (name + '.png')
        view = state.split('=')[0] or 'board'
        view = {'formatted': 'Chat', 'grid': 'Terminal', 'addterm': 'Shells', 'msg': 'Long draft',
                'more': 'More options', 'choose': 'Folder'}.get(view, view)
        caption = html.escape(f"{side} · {title} / {view}")
        if state.startswith('settings='):
            caption = side + ' · Settings / ' + state[9:]
        if not path.is_file() or not path.stat().st_size:
            missing.append(name)
            tile = f'<div>{caption} · Missing</div>'
        else:
            tile = f'<a href="{path.name}" target="_blank" rel="noopener"><img loading="lazy" src="{path.name}" alt="{caption}">{caption}</a>'
        pages.setdefault(f'{section} · {size} · {theme}', []).append(tile)
    if before:
        for key, tiles in list(pages.items()):
            compared = []
            for pos in range(0, len(tiles), 5):
                previous = []
                for j, tile in enumerate(tiles[pos:pos+5]):
                    name = re.search(r'href="([^"]+)"', tile)
                    path = before / name[1] if name else None
                    if not path or not path.is_file() or not path.stat().st_size:
                        previous.append('<div>Before · Missing</div>')
                        missing.append(f'{key} before {pos+j}')
                    else:
                        url = quote(os.path.relpath(path, folder))
                        previous.append(tile.replace(name[1], url))
                compared.extend(previous + tiles[pos:pos+5])
            for page in (0, 1):
                pages[f'Before / now · {key} · {page+1}'] = compared[page*20:page*20+20]
    body = ''.join('<section hidden>'+''.join(tiles)+'</section>' for tiles in pages.values())
    options = ''.join(f'<option>{key}</option>' for key in pages)
    (folder/'index.html').write_text("""<!doctype html><html lang=en><meta charset=utf-8>
<title>Switchboard · Desktop review</title><style>
*{box-sizing:border-box}body{background:#11151b;color:#eff4fa;margin:0;font:14px system-ui}
header{height:52px;display:flex;align-items:center;justify-content:space-between;padding:0 1vw}
select{font:inherit;background:#232d39;color:inherit;border:1px solid #8399ad;padding:6px}
section:not([hidden]){height:calc(100dvh - 52px);display:grid;grid-template:repeat(4,minmax(0,1fr))/repeat(5,minmax(0,1fr));gap:1vh .6vw;padding:0 1vw 1vh}
a,section div{color:#b9d9ff;display:flex;flex-direction:column;text-align:center;gap:3px;font-size:clamp(10px,1vw,15px);background:#202831}
section div{color:#ffbcae;justify-content:center}img{width:100%;min-height:0;flex:1;object-fit:contain}
a:focus-visible,a:hover{outline:2px solid #83bdff}</style>
<header><b>Desktop review</b><select aria-label="Review page">"""+options+"""</select>Open any picture at full size</header>"""+body+"""
<script>const menu=document.querySelector('select');menu.onchange=()=>document.querySelectorAll('section').forEach((s,i)=>s.hidden=i!==menu.selectedIndex);menu.onchange()</script></html>""", encoding='utf8')
    return missing


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('folder', type=Path)
    parser.add_argument('claude')
    parser.add_argument('codex')
    parser.add_argument('--theme', choices=THEMES, action='append')
    parser.add_argument('--size', choices=SIZES, action='append')
    parser.add_argument('--text-size', type=int, choices=TEXT_SIZES, default=100, help='Interface text percentage')
    parser.add_argument('--index-only', action='store_true')
    parser.add_argument('--before', type=Path, help='Optional earlier capture folder using the same frame names.')
    args = parser.parse_args()
    frames = list(plan((args.claude, args.codex), args.size or SIZES, args.theme or THEMES, args.text_size))
    folder = args.folder.resolve()
    if not args.index_only:
        if not os.environ.get('SWITCHBOARD_URL') or os.environ.get('SB_DRIVE_FILE'):
            parser.error('Set SWITCHBOARD_URL to a disposable fixture and unset SB_DRIVE_FILE.')
        if "'" in os.environ['SWITCHBOARD_URL'] or os.environ.get('SB_DRIVE'):
            parser.error('Use a plain fixture URL and no drive script.')
        folder.mkdir(parents=True, exist_ok=False)
        specs = [f'{name}:{state}:{theme}:{size}' for _, size, theme, name, state, _, _ in frames]
        env = dict(os.environ, SB_SHOT_TEXT=str(args.text_size))
        subprocess.run(['bash', str(HERE/'linux-shots.sh'), str(folder), *specs], check=True, env=env)
    missing = gallery(folder, frames, args.before)
    if missing:
        raise SystemExit(f'{len(missing)} missing frames. See index.html.')


if __name__ == '__main__':
    main()
