import importlib.util, os, unittest

HERE = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location('leakscan', os.path.join(HERE, '..', 'scripts', 'public', 'leakscan.py'))
leakscan = importlib.util.module_from_spec(spec)
spec.loader.exec_module(leakscan)


def found(text):
    out = []
    leakscan.check_text('t', text, [], False, out)
    return [str(x) for x in out]


class LeakscanEmailTest(unittest.TestCase):
    def test_githubs_own_addresses_pass(self):
        # Dependabot's update messages name GitHub's support address; merges are committed by noreply.
        self.assertEqual(found('If you have questions, contact support@github.com.'), [])
        self.assertEqual(found('Committed by noreply@github.com'), [])

    def test_a_personal_address_is_still_found(self):
        self.assertTrue(any('email address' in x for x in found('mail someone@personal-domain.net')))  # leakscan: allow


if __name__ == '__main__':
    unittest.main()
