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


if __name__ == '__main__':
    unittest.main()
