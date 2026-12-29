"""Every link in the docs to a heading leads to one. The site isn't built when one doesn't, and that only showed after a release."""
import re
import unittest
from pathlib import Path

DOCS = Path(__file__).resolve().parent.parent / 'docs'
FENCE = re.compile(r'^(```|~~~).*?^\1', re.S | re.M)
LINK = re.compile(r'\]\(([^)\s#]*\.md)?#([\w-]+)\)')


def anchors(text):
    """The ids of a page's headings, as the site makes them: a written {#id}, or the words."""
    out = set(re.findall(r'<a (?:id|name)="([^"]+)"', text)) | set(re.findall(r'\{[^}]*#([\w-]+)[^}]*\}', text))
    for title in re.findall(r'^#+ +(.+?) *(?:\{[^}]*\})?$', FENCE.sub('', text), re.M):
        slug = re.sub(r'[^\w\s-]', '', re.sub(r'\]\([^)]*\)', '', title)).strip().lower()
        out.add(re.sub(r'[\s-]+', '-', slug))
    return out


class DocsLinksTest(unittest.TestCase):
    def test_first_run_guides_name_the_setup_actions_and_manual_start(self):
        apps = (DOCS / 'apps.md').read_text(encoding='utf-8')
        install = (DOCS / 'install.md').read_text(encoding='utf-8')
        for page in (apps, install):
            self.assertIn('Set up this home computer', page)
        self.assertIn('Settings > Devices > Add a device', apps)
        self.assertIn('Stop or undo', apps)
        self.assertIn('off by default on a new install', install)
        self.assertIn('~/.local/bin/switchboard start', install)

    def test_setup_undo_guide_names_single_and_group_actions(self):
        guide = (DOCS / 'features/computer-setup.md').read_text(encoding='utf-8')
        for label in ('Undo', 'Undo listed changes', 'Undo changes and keep server running', 'Keep paired',
                      'Unpair selected devices', 'Confirm unpairing', 'Stop and back up server'):
            self.assertIn('**' + label + '**', guide)
        self.assertIn('Leave existing `.setup-backup` copies in place', guide)

    def test_first_install_examples_work_from_the_same_kit(self):
        install = (DOCS / 'install.md').read_text(encoding='utf-8')
        for target in ('mac', 'linux'):
            self.assertIn('--sb ./agent/sb.py --node ./native/dist/switchboard-node-' + target, install)
        self.assertIn(r'-Sb .\agent\sb.py -Node .\native\dist\switchboard-node.exe', install)
        quick = (DOCS / 'quickstart.md').read_text(encoding='utf-8')
        for text in ('Choose later', 'Connect by address', '~/.local/bin/switchboard start', 'home computer itself'):
            self.assertIn(text, quick)
        phone = (DOCS / 'features/pair-a-phone.md').read_text(encoding='utf-8')
        for text in ('Allow camera', 'Type code', 'Turn on the camera', 'Without one, use the link'):
            self.assertIn(text, phone)

    def test_public_guides_do_not_direct_people_to_private_files(self):
        pages = ('architecture.md', 'platforms.md', 'decisions.md', 'features/run-your-own-relay.md',
                 'diagrams/README.md', 'api/README.md')
        for name in pages:
            self.assertNotRegex((DOCS / name).read_text(encoding='utf-8'),
                                r'`(?:docs/(?:specs|plans)|ios|android-native|gateway|scripts/(?:relay|remote))/|[.]kt:\d')

    def test_every_link_to_a_heading_leads_to_one(self):
        pages = [*DOCS.glob('*.md'), *(DOCS / 'features').glob('*.md')]
        self.assertTrue(pages)
        bad = []
        for page in pages:
            for file, at in LINK.findall(FENCE.sub('', page.read_text(encoding='utf-8'))):
                to = (page.parent / file) if file else page
                if to.is_file() and at not in anchors(to.read_text(encoding='utf-8')):
                    bad.append(f'{page.relative_to(DOCS)}: {file}#{at}')
        self.assertEqual(bad, [])

    def test_every_page_is_in_the_menu_or_left_out_on_purpose(self):
        conf = (DOCS.parent / 'mkdocs.yml').read_text(encoding='utf-8')
        menu = set(re.findall(r'([\w./-]+\.md)\s*$', conf.split('\nnav:')[1], re.M))
        out = [ln.strip().strip('/') for ln in re.search(r'^exclude_docs: \|\n((?:  .+\n)+)', conf, re.M).group(1).splitlines()]
        pages = {p.relative_to(DOCS).as_posix() for p in DOCS.rglob('*.md')}
        left = sorted(p for p in pages - menu if not any(p == o or p.startswith(o + '/') for o in out))
        self.assertEqual(left, [], 'the site is not built with a page that has no place in mkdocs.yml')

    def test_a_public_page_links_only_to_public_pages(self):
        root = DOCS.parent
        file = root / 'scripts' / 'public' / 'paths.txt'
        if not file.is_file():
            self.skipTest('the public copy has no list')
        paths = [ln.strip() for ln in file.read_text(encoding='utf-8').splitlines() if ln.startswith('docs/')]
        public = lambda p: any(p == x or (x.endswith('/') and p.startswith(x)) for x in paths)
        conf = (root / 'mkdocs.yml').read_text(encoding='utf-8')
        bad = [f'menu: {m}' for m in re.findall(r'([\w./-]+\.md)\s*$', conf.split('\nnav:')[1], re.M) if not public(f'docs/{m}')]
        for page in DOCS.rglob('*.md'):
            if not public(page.relative_to(root).as_posix()):
                continue
            for to in re.findall(r'\]\(([^)\s#:]+\.md)', FENCE.sub('', page.read_text(encoding='utf-8'))):
                there = (page.parent / to).resolve()
                if DOCS.resolve() in there.parents and not public(there.relative_to(DOCS.resolve().parent).as_posix()):
                    bad.append(f'{page.relative_to(DOCS)}: {to}')
        self.assertEqual(sorted(bad), [], 'add them to scripts/public/paths.txt or take the link out')


if __name__ == '__main__':
    unittest.main()
