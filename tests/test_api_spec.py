"""Tests for scripts/api_spec.py strict client contract type checking."""
import shutil
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'scripts'))
import api_spec  # noqa: E402


class ApiSpecClientTypeTests(unittest.TestCase):
    def test_repo_client_contracts_pass_strict_type_checks(self):
        self.assertEqual(api_spec.check_client_types(), [])

    def test_rejects_wrong_declared_type_and_untyped_contract_fields(self):
        tmp = Path(tempfile.mkdtemp(prefix='sb-apispec-'))
        try:
            (tmp / 'rust.rs').write_text('pub struct X { pub online: String, pub label: String }\n', encoding='utf-8')
            (tmp / 'swift.swift').write_text('struct X { var online: Int; var label: String }\n', encoding='utf-8')
            bad_contracts = {
                'rust': {'files': ['rust.rs'], 'fields': ['online', 'label']},
                'swift': {'files': ['swift.swift'], 'fields': ['online', 'label']},
            }
            errs = api_spec.check_client_types(contracts=bad_contracts, root=tmp)
            self.assertEqual(len(errs), 2, errs)
            self.assertTrue(any('rust' in e and "'online'" in e for e in errs))
            self.assertTrue(any('swift' in e and "'online'" in e for e in errs))

            untyped = {'rust': {'files': ['rust.rs'], 'fields': ['no_such_type_field']}}
            errs2 = api_spec.check_client_types(contracts=untyped, root=tmp)
            self.assertEqual(len(errs2), 1)
            self.assertIn('no declared type', errs2[0])
        finally:
            shutil.rmtree(tmp, ignore_errors=True)


if __name__ == '__main__':
    unittest.main()
