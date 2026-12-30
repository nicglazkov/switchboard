"""Render the artwork with Playwright for Python and Chrome.

Place Inter variable in inter.woff2 beside this file. Use the board, new-chat,
question, iphone-chats and iphone-question captures in docs/screenshots.
"""
from pathlib import Path

from playwright.sync_api import sync_playwright

SOURCE = Path(__file__).resolve().parent
SCENES = {
    'hero': (1440, 1010),
    'social': (1280, 640),
    'download': (720, 144),
    'attention': (1440, 550),
    'answer': (1440, 520),
    'start': (1440, 440),
    'cost': (1440, 530),
    'diagram': (1440, 460),
    'attention-mobile': (760, 680),
    'answer-mobile': (760, 842),
    'start-mobile': (760, 408),
    'cost-mobile': (760, 590),
    'diagram-mobile': (760, 840),
}


def render():
    if not (SOURCE / 'inter.woff2').is_file():
        raise FileNotFoundError('Place Inter variable in inter.woff2 beside this script')
    with sync_playwright() as playwright:
        browser = playwright.chromium.launch(
            channel='chrome', args=['--disable-gpu', '--disable-partial-raster'])
        for theme in ('dark', 'light'):
            page = browser.new_page(color_scheme=theme)
            for name, (width, height) in SCENES.items():
                single = name in ('social', 'download')
                if single and theme == 'light':
                    continue
                scene = name.split('-')[0]
                page.set_viewport_size(dict(width=width, height=height))
                page.goto((SOURCE / 'art.html').as_uri() + f'?{scene}={theme}')
                page.evaluate('document.fonts.ready')
                page.evaluate('Promise.all(Array.from(document.images, i => i.decode()))')
                page.wait_for_timeout(150)
                output = name if single else f'{name}-{theme}'
                page.screenshot(path=SOURCE.parent / f'{output}.png', omit_background=True)
        browser.close()


if __name__ == '__main__':
    render()
