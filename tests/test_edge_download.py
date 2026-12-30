from pathlib import Path
import unittest


class EdgeDownload(unittest.TestCase):
    def test_first_download_help_is_specific_to_edge_and_the_release(self):
        for page in ('README.md', 'docs/quickstart.md', 'docs/install.md'):
            with self.subTest(page=page):
                lines = (Path(__file__).resolve().parents[1] / page).read_text(encoding='utf-8').splitlines()
                hint = next(line for line in lines if "isn't commonly downloaded" in line)
                for word in ('Edge', 'release', 'hover', '...', 'Keep', 'arrow', 'Keep anyway'):
                    self.assertIn(word, hint)
