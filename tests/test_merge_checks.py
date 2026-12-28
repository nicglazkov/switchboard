import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'scripts/agents'))
try:
    import merge_checks  # noqa: E402
except ImportError:
    raise unittest.SkipTest('the public copy does not have this script')


class MergeChecksTest(unittest.TestCase):
    def test_only_matching_successful_pr_jobs_count(self):
        repo, sha = {'full_name': 'sample/project'}, 'a' * 40
        pr = dict(number=1, head=dict(sha=sha), base=dict(repo=repo, ref='main'))
        protection = dict(required_pull_request_reviews={}, enforce_admins=dict(enabled=True),
                          allow_deletions=dict(enabled=False), allow_force_pushes=dict(enabled=False),
                          required_status_checks=dict(contexts=['Tests']))
        run = dict(repository=repo, id=3, head_sha=sha, run_attempt=2, status='completed',
                   conclusion='success', event='pull_request', pull_requests=[pr])
        job = dict(name='Tests', run_id=3, run_attempt=2, head_sha=sha, status='completed',
                   conclusion='success', started_at='today', steps=[dict(conclusion='success')])

        def check(r=run, j=job, policy=protection):
            return merge_checks.review(repo['full_name'], pr, policy, [(r, dict(total_count=1, jobs=[j]))], ['Tests'])

        self.assertEqual(check(), [])
        for change in (dict(conclusion='skipped'), dict(steps=[]), dict(run_attempt=1), dict(head_sha='b' * 40)):
            self.assertTrue(check(j={**job, **change}))
        self.assertTrue(check(r=dict(run, event='push')))
        self.assertTrue(check(policy=dict(protection, allow_force_pushes=dict(enabled=True))))
        self.assertTrue(check(policy={}))
