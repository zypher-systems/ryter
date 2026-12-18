"""Scoring regressions from real model formatting and incomplete workflows."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

from run import rescore, score, select_tasks


class Scoring(unittest.TestCase):
    def test_a_saved_review_phase_is_left_out_without_changing_cost_or_original(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            original = json.dumps({'total_usd':0.02, 'tasks':{'fixture':{'run':{
                'usd':0.02, 'phases':{'plan':{'exit':0}, 'build':{'exit':0},
                                      'review':{'exit':0, 'verdict':'PASS'}},
                'acceptance':[{'exit':0}]}}}})
            path = root / 'report.json'
            path.write_text(original)
            rescore(path)
            corrected = json.loads((root / 'report-rescored.json').read_text())
            run = corrected['tasks']['fixture']['run']
            self.assertNotIn('review', run['phases'])
            self.assertTrue(run['flow_completed'])
            self.assertEqual(corrected['total_usd'], 0.02)
            self.assertEqual(path.read_text(), original)

    def test_passing_hidden_tests_does_not_mean_both_modes_succeeded(self):
        row = {'acceptance':[{'exit':0}], 'phases':{'plan':{'exit':0}, 'build':{'exit':1}}}
        score(row)
        self.assertTrue(row['completed'])
        self.assertFalse(row['flow_completed'])
        row = {'acceptance':[{'exit':0}], 'phases':{'plan':{'exit':0}, 'build':{'exit':0}}}
        score(row)
        self.assertTrue(row['flow_completed'])
        row = {'acceptance':[{'exit':1}], 'phases':{'plan':{'exit':0}, 'build':{'exit':0}}}
        score(row)
        self.assertFalse(row['completed'] or row['flow_completed'])


class Selection(unittest.TestCase):
    def test_tasks_are_picked_by_name_and_level(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for name, level in [('b-hard', 'hard'), ('a-plain', None), ('c-hard', 'hard')]:
                (root / name).mkdir()
                (root / name / 'task.toml').write_text(
                    f'title = "{name}"\n' + (f'level = "{level}"\n' if level else ''))
            names = lambda tasks: [path.name for path, _spec in tasks]
            self.assertEqual(names(select_tasks(root)), ['a-plain', 'b-hard', 'c-hard'])
            self.assertEqual(names(select_tasks(root, level='hard')), ['b-hard', 'c-hard'])
            self.assertEqual(names(select_tasks(root, level='standard')), ['a-plain'])
            self.assertEqual(names(select_tasks(root, ['c-hard', 'a-plain'])), ['a-plain', 'c-hard'])
            self.assertEqual(names(select_tasks(root, ['a-plain'], 'hard')), [])
            self.assertEqual(select_tasks(root, ['b-hard'])[0][1]['title'], 'b-hard')


BENCH = Path(__file__).resolve().parent
# Half of MAX_TOOL_OUTPUT_BYTES in crates/ryter-core/src/tools/mod.rs: how much
# of each end a head-and-tail cut of a tool result keeps.
CUT_END = 16_000


class LongOutputTasks(unittest.TestCase):
    """The unchanged fixture of a long-output task fails only in the middle of
    its check's output, so a head-and-tail cut shows passing cases and the
    counts but no failure: the model has to read the middle or run again."""

    def check_output(self, task, command):
        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp) / 'repo'
            shutil.copytree(BENCH / task / 'repo', repo)
            env = dict(os.environ, PYTHONDONTWRITEBYTECODE='1')
            result = subprocess.run(command, cwd=repo, env=env, capture_output=True, timeout=120)
        self.assertEqual(result.returncode, 1, result.stderr.decode())
        return result.stdout

    def assert_failures_only_in_the_middle(self, output):
        self.assertGreater(len(output), 2 * CUT_END + 20_000)
        self.assertIn(b'FAIL ', output[CUT_END:-CUT_END])
        self.assertNotIn(b'FAIL ', output[:CUT_END])
        self.assertNotIn(b'FAIL ', output[-CUT_END:])
        self.assertNotIn(b'expected:', output[-CUT_END:])

    def test_semver_ranges_fails_only_in_the_middle(self):
        self.assert_failures_only_in_the_middle(
            self.check_output('semver-ranges', ['python3', 'run_cases.py']))

    @unittest.skipUnless(shutil.which('node'), 'node is not installed')
    def test_ts_business_days_fails_only_in_the_middle(self):
        self.assert_failures_only_in_the_middle(
            self.check_output('ts-business-days', ['node', 'test/cases.ts']))


if __name__ == '__main__':
    unittest.main()
