#!/usr/bin/env python3
"""Repeatable CLI acceptance: python3 scripts/acceptance.py [--binary PATH]."""
import argparse
import json
from pathlib import Path
import tempfile
import unittest

from simulated_provider import Fixture, Provider, reply
# The gate corpus draft's own tests (#133) run in this step: it needs no
# binary, and a step of its own would change the workflow.
from test_gate_corpus import GateCorpus  # noqa: F401


class Acceptance(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix='ryter-cli-')
        self.addCleanup(self.temp.cleanup)
        self.provider = Provider()
        self.addCleanup(self.provider.__exit__, None, None, None)
        self.fixture = Fixture(self.temp.name, BINARY, self.provider)

    def successful(self, *args):
        result, events = self.fixture.events(*args)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue(events)
        self.assertFalse(self.provider.errors)
        return events

    def test_reply_resume_and_spend(self):
        self.provider.responses.extend([reply(), reply('continued')])
        first = self.successful('-p', 'first fixture message')
        self.successful('-c', '-p', 'second fixture message')
        self.assertTrue(any('first fixture message' in str(m['content'])
                            for m in self.provider.requests[-1]['messages']))
        spend = next(e for e in first if e['kind'] == 'spend')
        self.assertAlmostEqual(spend['total_usd'], 0.00101)
        self.assertFalse(spend['incomplete'])

    def test_explicit_model_beats_saved_hat_route(self):
        hats = self.fixture.config.parent / 'hats.toml'
        hats.write_text('[plan]\nconnection="fixture"\nmodel="wrong-expensive-model"\n')
        self.provider.responses.append(reply())
        # hats.toml and --hat are the names from before 0.47: both still load.
        self.successful('--hat', 'plan', '--connection', 'fixture', '--model', 'fixture-model', '-p', 'plan')
        self.assertEqual(self.provider.requests[-1]['model'], 'fixture-model')
        self.assertIn('wrong-expensive-model', hats.read_text(), 'do not rewrite user defaults')

    def test_each_hat_is_sent_and_read_only_hats_refuse_writes(self):
        for hat in ['plan']:
            self.provider.responses.extend([reply('', [('write', {'path':'source.txt', 'content':'bad'})]), reply()])
            events = self.successful('--mode', hat, '--always-approve', '-p', 'try fixture edit')
            result = next(e for e in events if e['kind'] == 'tool_result')
            self.assertTrue(result['is_error'], hat)
            self.assertFalse((self.fixture.project / 'source.txt').exists())
            self.assertTrue(any(f'[mode: {hat}' in str(m['content'])
                                for m in self.provider.requests[-1]['messages']))
        # A mode that is gone is refused by name, before any request.
        before = len(self.provider.requests)
        result = self.fixture.run('--mode', 'audit', '-p', 'audit it')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('removed', result.stderr)
        self.assertEqual(len(self.provider.requests), before)

    def test_auto_mode_headless_plans_then_builds_without_asking(self):
        plan = {'title': 'Write it', 'plan': '- [ ] Write source.txt\n'}
        done = {'todos': [{'content': 'Write source.txt', 'status': 'completed'}]}
        self.provider.responses.extend([
            reply('', [('present_plan', plan)]),
            reply('', [('write', {'path': 'source.txt', 'content': 'made\n'})]),
            reply('', [('todo_write', done)]),
            reply('Wrote it.'),
        ])
        events = self.successful('--mode', 'auto', '-p', 'write source.txt')
        self.assertEqual((self.fixture.project / 'source.txt').read_text(), 'made\n')
        self.assertTrue(str(self.provider.requests[0]['messages'][-1]['content'])
                        .startswith('[mode: plan — auto:'))
        changed = [e for e in events if e['kind'] == 'mode_changed']
        self.assertEqual([e['role'] for e in changed], ['build'])
        todos = [e for e in events if e['kind'] == 'todos']
        self.assertEqual(todos[-1]['items'][0]['status'], 'completed')
        # Continued, it is still auto.
        self.provider.responses.append(reply('still here'))
        self.successful('-c', '-p', 'anything else?')
        self.assertTrue(str(self.provider.requests[-1]['messages'][-1]['content'])
                        .startswith('[mode: plan — auto:'))

    def test_interrupted_usage_is_kept_and_the_session_goes_on(self):
        # No spend limits since 0.47.2: an old budget key loads and is
        # ignored, and an incomplete bill is a floor, never a stop.
        self.fixture.configure('\n[spend]\nsession_budget_usd = 0.0001\n')
        self.provider.responses.append(reply(complete=False))
        result, events = self.fixture.events('-p', 'interrupted request')
        spend = next(e for e in events if e['kind'] == 'spend')
        self.assertTrue(spend['incomplete'])
        self.assertAlmostEqual(spend['total_usd'], 0.00101)
        before = len(self.provider.requests)
        self.provider.responses.append(reply())
        resumed, _ = self.fixture.events('-c', '-p', 'go on')
        self.assertEqual(resumed.returncode, 0, (result.stderr, resumed.stderr))
        self.assertEqual(len(self.provider.requests), before + 1)

    def test_version_ignores_invalid_config_and_missing_connection_fails(self):
        self.fixture.config.write_text('invalid TOML')
        result = self.fixture.run('--version')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue(result.stdout.startswith('ryter '))
        self.fixture.configure()
        result = self.fixture.run('--connection', 'missing', '-p', 'no request')
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(self.provider.requests, [])

    def test_torn_transcript_resumes_with_recovery_notice(self):
        self.provider.responses.extend([reply(), reply()])
        self.successful('-p', 'preserve me')
        transcript, = self.fixture.config.parent.glob('sessions/*/*/transcript.jsonl')
        with transcript.open('ab') as stream:
            stream.write(b'{"role":"assistant","content":"torn')
        events = self.successful('-c', '-p', 'resume after tear')
        self.assertTrue(list(transcript.parent.glob('transcript.jsonl.recovery-*.bak')))
        self.assertTrue(any(e['kind'] == 'notice' and 'recover' in e['message'].lower() for e in events))
        self.assertIn('preserve me', transcript.read_text())


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, default=Path('target/debug/ryter'))
    args, rest = parser.parse_known_args()
    BINARY = args.binary.resolve()
    unittest.main(argv=['acceptance', *rest], verbosity=2)
