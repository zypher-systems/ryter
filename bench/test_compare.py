"""The comparison runner's parsing, pricing and summary, on recorded shapes of
each tool's output. No tool is run and nothing is paid."""
import json
import tempfile
import unittest
from pathlib import Path

from compare import (Run, allowance, cap_text, changed_files, charge, command_for, markdown, merge_into, parse_config,
                     parse_price, price_tokens, prompt_for, stale_directories, summarize)


def lines(*rows):
    return '\n'.join(json.dumps(r) for r in rows) + '\n'


class Runs(unittest.TestCase):
    def test_a_run_is_a_tool_and_a_model_and_ryter_names_its_connection(self):
        r = Run('ryter=anthropic:claude-sonnet-4-5')
        self.assertEqual((r.tool, r.connection, r.model), ('ryter', 'anthropic', 'claude-sonnet-4-5'))
        self.assertEqual(r.key, 'ryter=anthropic:claude-sonnet-4-5')
        r = Run('opencode=anthropic/claude-sonnet-4-5')
        self.assertEqual((r.tool, r.connection, r.model), ('opencode', None, 'anthropic/claude-sonnet-4-5'))
        for bad in ['ryter=claude-sonnet-4-5', 'cursor=x', 'claude', 'codex=', 'ryter=:m', 'ryter=c:']:
            with self.assertRaises(ValueError, msg=bad):
                Run(bad)

    def test_a_labelled_ryter_arm_is_an_ablation_on_the_same_model(self):
        r = Run('ryter@no-map=openrouter:z-ai/glm-5.3')
        self.assertEqual((r.tool, r.label, r.connection, r.model), ('ryter', 'no-map', 'openrouter', 'z-ai/glm-5.3'))
        self.assertEqual(r.key, 'ryter@no-map=openrouter:z-ai/glm-5.3')
        self.assertNotEqual(r.directory, Run('ryter=openrouter:z-ai/glm-5.3').directory)
        self.assertEqual(r.config_text, '')
        for bad in ['opencode@x=p/m', 'ryter@=c:m', 'ryter@a b=c:m']:
            with self.assertRaises(ValueError):
                Run(bad)
        with tempfile.TemporaryDirectory() as d:
            path = Path(d) / 'no-map.toml'
            path.write_text('[map]\nchars = 0\n')
            self.assertEqual(parse_config(f'no-map={path}'), ('no-map', '[map]\nchars = 0\n'))
            path.write_text('[map\n')
            with self.assertRaises(ValueError):
                parse_config(f'no-map={path}')
            with self.assertRaises(ValueError):
                parse_config(f'no-map={d}/missing.toml')
            with self.assertRaises(ValueError):
                parse_config('no-map')

    def test_two_models_of_one_tool_get_their_own_directories(self):
        a, b = Run('ryter=anthropic:claude-sonnet-4-5'), Run('ryter=anthropic:claude-opus-4-5')
        self.assertEqual(a.directory, 'ryter-anthropic-claude-sonnet-4-5')
        self.assertNotEqual(a.directory, b.directory)
        self.assertEqual(Run('opencode=anthropic/claude-sonnet-4-5').directory, 'opencode-anthropic-claude-sonnet-4-5')

    def test_runs_whose_keys_differ_only_in_punctuation_are_refused(self):
        from compare import main
        with self.assertRaises(SystemExit):
            main(['--run', 'opencode=anthropic/claude-sonnet-4-5', '--run', 'opencode=anthropic-claude-sonnet-4-5',
                  '--budget', '1', '--dry-run'])

    def test_every_tool_runs_without_asking_and_ryter_is_sandboxed(self):
        prompt = 'do the thing'
        ryter = command_for(Run('ryter=or:m'), '/bin/ryter', prompt, 0.5)
        self.assertEqual(ryter[:3], ['/bin/ryter', '--json', '--mode'])
        self.assertIn('--always-approve', ryter)
        self.assertIn('--no-mcp', ryter)
        self.assertEqual(ryter[ryter.index('--sandbox') + 1], 'workspace')
        self.assertEqual(ryter[-1], prompt)
        claude = command_for(Run('claude=sonnet'), '/bin/ryter', prompt, 0.5)
        self.assertIn('--dangerously-skip-permissions', claude)
        self.assertEqual(claude[claude.index('--max-budget-usd') + 1], '0.50')
        self.assertEqual(claude[claude.index('--output-format') + 1], 'json')
        codex = command_for(Run('codex=gpt'), '/bin/ryter', prompt, 0.5)
        self.assertEqual(codex[:3], ['codex', 'exec', '--json'])
        self.assertEqual(codex[codex.index('--sandbox') + 1], 'workspace-write')
        self.assertEqual(codex[-1], prompt)
        opencode = command_for(Run('opencode=p/m'), '/bin/ryter', prompt, 0.5)
        self.assertEqual(opencode[:2], ['opencode', 'run'])
        self.assertIn('--auto', opencode)
        self.assertIn('--standalone', opencode)
        self.assertEqual(opencode[-1], prompt)
        kilo = command_for(Run('kilo=p/m'), '/bin/ryter', prompt, 0.5)
        self.assertEqual(kilo[:2], ['kilo', 'run'])
        self.assertIn('--auto', kilo)
        self.assertEqual(kilo[kilo.index('--dir') + 1], '.')
        self.assertEqual(kilo[kilo.index('--format') + 1], 'json')
        self.assertEqual(kilo[-1], prompt)

    def test_the_prompt_is_the_scope_and_the_brief(self):
        p = prompt_for({'brief': '\nFix it.\nDone when tests pass.\n'})
        self.assertTrue(p.startswith('Work only in this project'))
        self.assertTrue(p.endswith('Fix it.\nDone when tests pass.\n'))
        p = prompt_for({'brief': 'Three steps.', 'tasks': [{'brief': 'one'}, {'brief': 'two'}]})
        self.assertIn('Three steps.\none\ntwo\n', p)


class Prices(unittest.TestCase):
    def test_a_price_is_three_rates_per_million(self):
        model, price = parse_price('gpt-5.2=1.75,0.175,14')
        self.assertEqual(model, 'gpt-5.2')
        self.assertEqual(price, {'input': 1.75, 'cached': 0.175, 'output': 14.0})
        self.assertAlmostEqual(price_tokens({'input': 1_000_000, 'cached': 2_000_000, 'output': 100_000}, price),
                               1.75 + 0.35 + 1.4)
        for bad in ['gpt=1,2', 'gpt=a,b,c', '=1,2,3', 'gpt=1,-2,3']:
            with self.assertRaises(ValueError, msg=bad):
                parse_price(bad)

    def test_changed_files_are_the_tools_own(self):
        status = ' M cli.py\n?? __pycache__/\n?? shop/__pycache__/\n?? .ryter/run.toml\n?? shop/errors.py\n'
        self.assertEqual(changed_files(status), ['cli.py', 'shop/errors.py'])
        self.assertEqual(changed_files(''), [])

    def test_the_allowance_keeps_the_reserve(self):
        self.assertAlmostEqual(allowance(5.0, 0.0), 4.9)
        self.assertAlmostEqual(allowance(5.0, 4.85), 0.05)
        self.assertEqual(allowance(5.0, 4.95), 0.0)
        self.assertEqual(allowance(5.0, 6.0), 0.0)
        # Whole cents: the documented floor starts a task, and a remainder a
        # hair under a cent in floating point is still a cent.
        self.assertEqual(allowance(0.11, 0.0), 0.01)
        self.assertEqual(allowance(10.0, 9.89), 0.01)
        self.assertEqual(allowance(10.0, 9.894), 0.0)
        self.assertEqual(allowance(1.0, 0.0), 0.90)

    def test_a_cap_is_never_written_as_zero(self):
        # Written as 0 a cap is no cap, so under half a cent is refused.
        self.assertEqual(cap_text(0.5), '0.50')
        self.assertEqual(cap_text(0.014), '0.01')
        for cap in [0.004, 0.0, 0.00499]:
            with self.assertRaises(ValueError, msg=cap):
                cap_text(cap)
        with self.assertRaises(ValueError):
            command_for(Run('claude=sonnet'), '/bin/ryter', 'p', 0.004)


class Charges(unittest.TestCase):
    def test_ryter_is_the_sum_of_its_spend_events_and_stops_on_incomplete(self):
        out = lines({'kind': 'turn_started'},
                    {'kind': 'spend', 'total_usd': 0.01, 'incomplete': False, 'input_tokens': 100,
                     'cached_tokens': 50, 'output_tokens': 10, 'model': 'm'},
                    {'kind': 'spend', 'total_usd': 0.02, 'incomplete': False, 'input_tokens': 200,
                     'cached_tokens': 0, 'output_tokens': 20, 'model': 'm'})
        c = charge(Run('ryter=c:m'), out)
        self.assertEqual((c['usd'], c['priced_by'], c['calls']), (0.03, 'tool', 2))
        self.assertEqual((c['input'], c['cached'], c['output']), (300, 50, 30))
        broken = out + lines({'kind': 'spend', 'total_usd': None, 'incomplete': True,
                              'input_tokens': 0, 'cached_tokens': 0, 'output_tokens': 0, 'model': 'm'})
        c = charge(Run('ryter=c:m'), broken)
        self.assertIsNone(c['usd'])
        self.assertFalse(c['complete'])
        self.assertIsNone(charge(Run('ryter=c:m'), 'not json\n')['usd'])

    def test_ryter_says_how_fast_each_call_came(self):
        out = lines({'kind': 'spend', 'total_usd': 0.01, 'incomplete': False, 'input_tokens': 1, 'cached_tokens': 0,
                     'output_tokens': 100, 'model': 'm', 'ttft_ms': 400, 'duration_ms': 2400},
                    {'kind': 'spend', 'total_usd': 0.01, 'incomplete': False, 'input_tokens': 1, 'cached_tokens': 0,
                     'output_tokens': 900, 'model': 'm', 'ttft_ms': 800, 'duration_ms': 1800, 'estimated': True},
                    {'kind': 'spend', 'total_usd': 0.01, 'incomplete': False, 'input_tokens': 1, 'cached_tokens': 0,
                     'output_tokens': 5, 'model': 'm'})
        c = charge(Run('ryter=c:m'), out)
        self.assertEqual(c['ttft_ms'], [400, 800])
        self.assertEqual((c['generated_tokens'], c['generating_ms']), (100, 2000), 'an estimate is not a speed')
        self.assertEqual((c['input'], c['output']), (2, 105), 'an estimate is not counted in the tokens')
        self.assertEqual(c['calls'], 3)
        report = {'runs': ['ryter=c:m', 'claude=s'],
                  'tasks': {'a': {'results': {'ryter=c:m': {'solved': True, 'usd': 0.03, 'seconds': 60, 'charge': c},
                                              'claude=s': {'solved': True, 'usd': 0.03, 'seconds': 60,
                                                           'charge': {'calls': 1}}}},
                            # A task that never finished: no `solved`, so its calls
                            # count in no column, the speed ones included.
                            'b': {'results': {'ryter=c:m': {'error': 'gone', 'seconds': 5,
                                                            'charge': {'ttft_ms': [9000],
                                                                       'generated_tokens': 10,
                                                                       'generating_ms': 1000}}}}}}
        rows = {s['run']: s for s in summarize(report)}
        self.assertEqual(rows['ryter=c:m']['tasks'], 1)
        self.assertEqual(rows['ryter=c:m']['median_ttft_ms'], 600)
        self.assertAlmostEqual(rows['ryter=c:m']['tokens_per_second'], 50.0)
        self.assertIsNone(rows['claude=s']['median_ttft_ms'])
        self.assertIsNone(rows['claude=s']['tokens_per_second'])

    def test_ryter_names_the_hosts_that_served_it(self):
        out = lines({'kind': 'spend', 'total_usd': 0.02, 'incomplete': False, 'input_tokens': 1, 'cached_tokens': 0,
                     'output_tokens': 1, 'model': 'm', 'host': 'Baseten'},
                    {'kind': 'spend', 'total_usd': 0.001, 'incomplete': False, 'input_tokens': 1, 'cached_tokens': 0,
                     'output_tokens': 1, 'model': 'm', 'host': 'Wafer'},
                    {'kind': 'spend', 'total_usd': 0.02, 'incomplete': False, 'input_tokens': 1, 'cached_tokens': 0,
                     'output_tokens': 1, 'model': 'm', 'host': 'Baseten'},
                    {'kind': 'spend', 'total_usd': 0.01, 'incomplete': False, 'input_tokens': 1, 'cached_tokens': 0,
                     'output_tokens': 1, 'model': 'm'})
        self.assertEqual(charge(Run('ryter=c:m'), out)['hosts'], {'Baseten': 2, 'Wafer': 1})
        self.assertEqual(charge(Run('opencode=p/m'), lines({'type': 'step_finish'}))['hosts'], {})

    def test_claude_code_reports_its_own_dollars(self):
        out = json.dumps({'type': 'result', 'subtype': 'success', 'is_error': False, 'num_turns': 7,
                          'total_cost_usd': 0.1234, 'duration_ms': 90_000, 'result': 'done',
                          'usage': {'input_tokens': 500, 'cache_read_input_tokens': 40_000,
                                    'cache_creation_input_tokens': 2_000, 'output_tokens': 900}})
        c = charge(Run('claude=sonnet'), out)
        self.assertEqual((c['usd'], c['priced_by'], c['calls']), (0.1234, 'tool estimate', 7))
        self.assertEqual((c['input'], c['cached'], c['output']), (500, 40_000, 900))
        self.assertIsNone(charge(Run('claude=sonnet'), 'Error: not logged in\n')['usd'])

    def test_codex_reports_tokens_and_is_priced_from_the_table(self):
        out = lines({'type': 'thread.started', 'thread_id': 't'},
                    {'type': 'turn.completed', 'usage': {'input_tokens': 10_000, 'cached_input_tokens': 8_000,
                                                          'output_tokens': 1_000, 'reasoning_output_tokens': 300}},
                    {'type': 'turn.completed', 'usage': {'input_tokens': 12_000, 'cached_input_tokens': 11_000,
                                                          'output_tokens': 500, 'reasoning_output_tokens': 0}})
        price = {'input': 2.0, 'cached': 0.2, 'output': 10.0}
        c = charge(Run('codex=gpt'), out, price)
        # Codex counts cached tokens inside input_tokens.
        self.assertEqual((c['input'], c['cached'], c['output'], c['calls']), (3_000, 19_000, 1_500, 2))
        self.assertAlmostEqual(c['usd'], (3_000 * 2.0 + 19_000 * 0.2 + 1_500 * 10.0) / 1e6)
        self.assertEqual(c['priced_by'], 'table')
        self.assertIsNone(charge(Run('codex=gpt'), out)['usd'])

    def test_opencode_reports_cost_per_step_or_falls_back_to_the_table(self):
        step = lambda cost, inp, read, out_, reason: {'type': 'step_finish', 'part': {
            'type': 'step-finish', 'cost': cost,
            'tokens': {'input': inp, 'output': out_, 'reasoning': reason, 'cache': {'read': read, 'write': 0}}}}
        out = lines({'type': 'step_start', 'part': {}}, step(0.004, 100, 3_000, 50, 10),
                    {'type': 'text', 'part': {'text': 'done'}}, step(0.006, 200, 3_500, 80, 0))
        c = charge(Run('opencode=p/m'), out)
        self.assertAlmostEqual(c['usd'], 0.010)
        self.assertEqual((c['priced_by'], c['calls']), ('tool', 2))
        self.assertAlmostEqual(charge(Run('kilo=p/m'), out)['usd'], 0.010, msg='Kilo prints the same events')
        self.assertEqual((c['input'], c['cached'], c['output']), (300, 6_500, 140))
        free = lines(step(0, 100, 0, 50, 0))
        self.assertIsNone(charge(Run('opencode=p/m'), free)['usd'])
        c = charge(Run('opencode=p/m'), free, {'input': 1.0, 'cached': 0.1, 'output': 5.0})
        self.assertAlmostEqual(c['usd'], (100 * 1.0 + 50 * 5.0) / 1e6)
        self.assertEqual(c['priced_by'], 'table')


class Summary(unittest.TestCase):
    def report(self):
        def row(solved, usd, seconds=60, by='tool', timed_out=False, calls=4, hosts=None):
            return {'solved': solved, 'usd': usd, 'seconds': seconds, 'timed_out': timed_out,
                    'charge': {'priced_by': by, 'calls': calls, 'hosts': hosts or {}}, 'acceptance': []}
        return {'date': '2026-10-22', 'ryter': 'abc1234', 'runs': ['ryter=c:m', 'claude=s', 'codex=g'],
                'versions': {'ryter': 'ryter 0.37.0', 'claude': None, 'codex': 'codex-cli 0.1'},
                'budget_usd': 5.0, 'timeout_seconds': 600, 'total_usd': 0.9,
                'prices': {'g': {'input': 2.0, 'cached': 0.2, 'output': 10.0}},
                'tasks': {'a': {'results': {'ryter=c:m': row(True, 0.10, hosts={'Baseten': 4}),
                                            'claude=s': row(True, 0.30, by='tool estimate'),
                                            'codex=g': row(False, 0.05, 600, 'table', True)}},
                          'b': {'results': {'ryter=c:m': row(True, 0.20, 120, calls=6, hosts={'Baseten': 1, 'Wafer': 5}),
                                            'claude=s': row(False, 0.25),
                                            'codex=g': {'error': 'fixture trust failed', 'usd': None}}}}}

    def test_solved_per_dollar_is_solved_over_cost(self):
        rows = {s['run']: s for s in summarize(self.report())}
        ryter = rows['ryter=c:m']
        self.assertEqual((ryter['tasks'], ryter['solved']), (2, 2))
        self.assertAlmostEqual(ryter['usd'], 0.30)
        self.assertAlmostEqual(ryter['usd_per_solved'], 0.15)
        self.assertAlmostEqual(ryter['solved_per_usd'], 2 / 0.30)
        self.assertAlmostEqual(ryter['median_minutes'], 1.5)
        self.assertEqual(ryter['median_rounds'], 5)
        claude = rows['claude=s']
        self.assertEqual((claude['solved'], claude['usd']), (1, 0.55))
        codex = rows['codex=g']
        # The errored task is not a result; the timed-out one is a failure.
        self.assertEqual((codex['tasks'], codex['solved'], codex['timed_out']), (1, 0, 1))
        self.assertIsNone(codex['usd_per_solved'])
        self.assertEqual(codex['solved_per_usd'], 0.0, 'nothing solved is zero per dollar, not unknown')
        self.assertTrue(codex['table_priced'])

    def test_a_rerun_drops_the_tools_results_and_spend_and_keeps_the_others(self):
        report = merge_into(self.report(), ['codex=g', 'opencode=o'])
        self.assertEqual(report['runs'], ['ryter=c:m', 'claude=s', 'codex=g', 'opencode=o'])
        self.assertNotIn('codex=g', report['tasks']['a']['results'])
        self.assertIn('ryter=c:m', report['tasks']['a']['results'])
        # a's codex row cost $0.05; b's had no cost
        self.assertAlmostEqual(report['total_usd'], 0.85)
        md = markdown(dict(report, reruns=[{'date': '2026-10-23', 'runs': ['codex=g'], 'budget_usd': 2.0}]))
        self.assertIn('Budget $7.00', md)
        self.assertIn('Run again on 2026-10-23, replacing their earlier results: `codex=g`.', md)
        self.assertIn('| a | ✓ $0.100 | ✓ $0.300 | not run | not run |', md)

    def test_a_rerun_removes_only_the_directories_of_the_results_it_replaces(self):
        report = self.report()
        report['tasks']['a']['results']['codex=g']['directory'] = 'a/codex-g'
        # b's codex row is from before directories were recorded: the tool's name.
        self.assertEqual(stale_directories(report, ['codex=g', 'opencode=o']), ['a/codex-g', 'b/codex'])
        self.assertEqual(stale_directories(report, ['opencode=o']), [])

    def test_an_unpriced_task_leaves_the_run_without_a_cost(self):
        report = self.report()
        report['tasks']['a']['results']['claude=s']['usd'] = None
        claude = {s['run']: s for s in summarize(report)}['claude=s']
        self.assertIsNone(claude['usd'])
        self.assertEqual(claude['solved'], 1)

    def test_the_markdown_has_the_summary_the_matrix_and_the_rates(self):
        md = markdown(self.report())
        self.assertIn('# Tasks solved per dollar — 2026-10-22', md)
        self.assertIn('| `ryter=c:m` | 2/2 | $0.300 | $0.150 | 6.7 | 1.5 | 5 | — | — | 0 |', md)
        self.assertIn('| `codex=g` | 0/1 | $0.050 * | — | 0.0 | 10.0 | 4 | — | — | 1 |', md)
        self.assertIn('| `claude=s` | 1/2 | $0.550 † | $0.550 | 1.8 | 1.0 | 4 | — | — | 0 |', md)
        self.assertIn("† the tool's own estimate of the cost at list prices", md)
        self.assertIn('`g` $2.0/0.2/10.0 per million', md)
        self.assertIn('| a | ✓ $0.100 | ✓ $0.300 | ✗ $0.050 (timed out) |', md)
        self.assertIn('| b | ✓ $0.200 | ✗ $0.250 | error: fixture trust failed |', md)
        self.assertIn('claude (version unknown)', md)
        self.assertIn('Hosts that served the calls, where the tool names them: `ryter=c:m` Baseten (5), Wafer (5).', md)

    def test_a_report_without_hosts_says_nothing_about_them(self):
        report = self.report()
        for task in report['tasks'].values():
            for r in task['results'].values():
                r.get('charge', {}).pop('hosts', None)
        self.assertNotIn('Hosts', markdown(report))


if __name__ == '__main__':
    unittest.main()
