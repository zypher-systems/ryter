# Benchmark tasks

The runner validates every selected reference solution and confirms that its
unchanged fixture fails hidden acceptance before any provider call. It uses fresh
repositories and isolated homes for simulated runs, and writes reports and logs
under ignored `target/` directories.

```sh
cargo build --workspace --locked
python3 scripts/acceptance.py
python3 bench/run.py --mode reference
python3 bench/run.py --mode simulated
# Intentional broken builder: the hidden checks must catch it.
python3 bench/run.py --mode simulated --simulate-broken-build --task pager-off-by-one
```

The simulated provider scripts plan and build turns through the real CLI,
permission gate, filesystem tools, session persistence and spending code. Its
builder writes reference answers; its charges are synthetic. Those scores
validate the harness, not a model's ability. The broken-builder control leaves
the fixture unchanged; the hidden checks must catch that, and the run exits
non-zero if one of them passes. The review phase went with the audit mode in
0.56.2; `--rescore` leaves a saved report's review phase out.

Live runs are opt-in and use the app's existing configured connection and key.
The runner never copies credentials. It explicitly selects the model for every
mode and uses `workspace` sandboxing, so live mode requires Linux/Landlock and a
private Ryter home outside shared scratch. Use only a budget the user approved:

```sh
python3 bench/run.py --mode live --connection openrouter \
  --model qwen/qwen3-coder-flash --budget 5.00
```

Live mode writes ordinary session/spending records and remembers its last route
in the configured Ryter home. It trusts only its newly generated fixture projects
for their run-file configuration. The runner's own `--budget` is checked between
tasks, with a $0.10 reserve; since 0.56.2 Ryter has no spend cap of its own, so a
single task can pass its $0.35 allowance by what it costs. It stops on incomplete
accounting. This is the runner's budget, not an OpenRouter account credit limit. The model and conservative fallback rates are pinned in the
runner; review current provider pricing before changing them. Reported provider
costs take precedence. No CI job runs live mode.

Plan replies are headless proposals, followed by the harness's explicit build
instruction. Headless `--always-approve` covers the fixture's run file within the
build mode's policy. The complete interactive approval protocol is separately
covered by `agent::tests::acceptance`, including plan approval, approved
run commands, resume, undo/redo, later user edits and commit receipts.

`--task NAME` selects tasks; `--output PATH` chooses a new report directory.
`report.json` records source hashes, prerequisites, baseline/reference results,
per-mode outcomes, hidden acceptance, false review passes and recorded cost.
Hidden tests are copied into the live project only after all modes finish. Inspect
saved phase events to distinguish expected negative checks from harness errors.

Each task:

```
<task>/task.toml   title, brief, files (scope), checks (the gate), accept (hidden), needs
<task>/repo/       the fixture the work is done in
<task>/hidden/     acceptance tests, copied in only after the work is done
<task>/solution/   a reference answer; never shown to the model
```

`needs` lists commands that must succeed for the task to run on a machine, such
as `cargo --version`.

| Task | Level | Language | What it asks for |
|---|---|---|---|
| `cli-limit-flag` | standard | Python | a new flag on a small CLI |
| `pager-off-by-one` | standard | Python | a one-function bug fix |
| `rename-across-files` | standard | Python | a rename and its callers |
| `slugify` | standard | Python | a new function with edge cases |
| `inventory-reorder` | standard | Python | a feature across four modules, one of them new |
| `settings-overrides` | standard | Python | bugs in two modules that only show together |
| `rust-durations` | standard | Rust | a parser, its errors and a formatter, across three modules |
| `ts-event-bus` | standard | TypeScript | new behaviour in two modules, run by Node with no build |
| `split-stats-report` | standard | Python | work split into three steps, two of them independent |
| `runner-script` | standard | Python | a feature in a project whose tests run only through its own script |
| `expr-precedence` | hard | Python | a parser with four precedence levels, a right-associative power, unary minus and error positions |
| `migrate-dependencies` | hard | Python | dependency order with a stable tie-break, cycle reporting, a run that survives a failure, atomic state |
| `rust-csv-borrow` | hard | Rust | a quoted-field CSV reader whose fields borrow from the input unless they must not |
| `ts-debounce` | hard | TypeScript | debounce with leading, trailing and maxWait against an injected clock, and throttle on it |
| `config-interpolation` | hard | Python | `${key}` references in config values with section scope, escapes, and cycle and unknown-key reports |
| `rate-limiter` | hard | Python | a token bucket with continuous refill, retry-after rounded to the millisecond, and least-recently-used keys forgotten |
| `rust-lru-ttl` | hard | Rust | an LRU cache with expiry against an injected clock: boundaries, recency, eviction order, capacity zero |
| `rust-glob` | hard | Rust | a glob matcher with segments, `**`, classes, escapes, error positions and case and leading-dot options |
| `ts-json-patch` | hard | TypeScript | JSON Pointer escapes and every JSON Patch operation, atomic, with errors that say which operation |
| `ts-cron` | hard | TypeScript | a cron parser with steps, names and both day fields, and the next run in UTC |
| `semver-ranges` | hard | Python | SemVer precedence and npm ranges (`^`, `~`, partials, hyphens, the prerelease rule), checked by a case runner that prints about 90 KB |
| `ts-business-days` | hard | TypeScript | a business-day calendar: observed and nth-weekday holidays across the year's turn, counting back, input errors, checked by a case runner that prints about 60 KB |
| `money-in-cents` | hard | Python | a float till moved to whole cents in seven modules: half-to-even ties, largest-remainder allocation, tax once per class |

A task's level is `level` in its `task.toml`; a task that says none is
standard. `--level standard` or `--level hard` picks one level on either
runner; without it every task runs. The standard tasks are the ones a current
model solves; the hard ones each turn on a rule the brief states and the
visible tests do not check, the kind of thing the published runs showed a
model getting wrong (`ts-event-bus`, where every Mistral run broke `off` and
emitted the wildcard twice): a parser's precedence and where an error points,
an order that must be the same on every run and a run that must leave the
state file consistent after a failure, a reader that must not copy, the
timing of leading, trailing and maxWait calls, reference scope and cycle
messages, a bucket's exact boundary and rounding, a cache's expiry at the
boundary and its eviction order, `**` and a literal leading dot, a patch that
must leave the document untouched when it fails, and cron's either-day rule.
Ten standard tasks and thirteen hard ones.

Three of the hard tasks measure how a harness copes with size rather than a
single rule. `semver-ranges` and `ts-business-days` are checked by a runner
that prints every case, one line each, with a failure's expected and actual
values printed where the case falls: a passing run prints about 94 KB and
58 KB, an unchanged fixture about 128 KB and 75 KB. The cases are ordered so
that the unchanged fixture passes everything in the first and last 16 KB of
its output, the two ends a 32 KB head-and-tail cut keeps, and fails only in
the middle (`test_run.py` holds this). The runner's last line gives only the
counts, and the output is in no test runner's format, so a cut output shows
that cases failed but not which. That is what a harness that keeps the full
output of a long run (0.65.0) is measured on: whether the model reads the
middle or runs the checks again. `money-in-cents` changes seven modules of
one package, every one of them needed for the hidden tests.

Visible checks are deliberately weaker than the hidden tests. Work that passes
the checks and its review but fails the hidden tests is a **false pass**: the
number that says how far a review can be trusted.

## Running the bench from the binary

The fixtures (each task's `task.toml`, `repo/` and `hidden/`, never a solution)
are embedded in `ryter` at build time (`crates/ryter-bench`), so a user runs the
same tasks on their own model and key without a checkout:

```sh
ryter bench --list                               # the tasks and their levels
ryter bench --level hard                         # the hard tasks on the default route
ryter bench --task slugify --connection anthropic -m claude-sonnet-4-5
ryter bench --level hard --repeat 3              # the same run three times: how far it agrees
```

`--repeat N` (and `runs of each` on the panel) runs every model N times on the
same tasks, a round of every model at a time. The table then has a stability
section: for each model, the tasks solved in each run, how many tasks came out
the same in every run, which did not, and each run's median minutes. With the
tasks solved (accuracy) and the median minutes (speed), that is the third
figure the 1.0 thresholds are read against.

`/benchmark` in the TUI is the same run from a form: connection, models (picked
from the connection's list, with context and prices), level and
sandbox, with the tasks ticking through in a panel and the headline in the chat.
Several models (`-m` repeated from the shell, `-m connection=model` for one on
another connection) run in turn and end in a
comparison, a line per model, most solved first then cheapest, and the tasks
against the models: the way to pick the cheapest model with a clean sheet for
a job. Either way each task runs in a fresh copy under the build mode as
its own `ryter` process (`--json --mode build --always-approve`, the user's
environment for its login, updates off in the copy's `.ryter/config.toml`,
`--no-remember` so the run leaves the user's default connection and last model
alone), and is scored by its hidden tests in the bare environment described
below, under the same sandbox as the build mode had: the tests import and build
what the model wrote. The mode runs under a leader process of Ryter's own
(`ryter bench-lead`), a Linux child subreaper: a process of the mode's whose
parent exits is reparented to the leader rather than to `init`, so the mode's
tree is whole however a process detaches (`setsid`, a scrubbed environment, a
daemon's double fork), and when the mode ends, or the runner ends it, the
leader stops and kills everything under itself before it exits. A task whose
tree could not be emptied is not scored, and a leader that did not come back
to say so within its grace counts the same. The leader is the mode's parent and
runs as the same user, so a command of the model's could kill it; the mode's
Landlock sandbox keeps it from signalling anything outside the sandbox (Linux
6.12 and later), and where it cannot (the sandbox `off`, an older kernel) the
run says so at its start. A guard lost that way is a task unscored, the run
and the comparison stopped (what the model left behind would see the next
model's tests), and `ryter bench`, which runs as a subreaper with nothing but
the bench under it, ends what the dead guard left; the TUI cannot tell those
from a session's own commands and says to end them by hand. macOS has no equivalent (its
kernel refuses `kqueue`'s `NOTE_TRACK`, which would follow every fork), so a
process the model detached could not be found with certainty there: the bench
runs on Linux only, and `ryter bench` and `/benchmark` say so instead of
running. The scoring is done on a copy of the model's tree made only then
(build output and `.git` left out).
The hidden tests travel in the binary deflated and
masked, so the binary, which the sandbox lets a model read, does not show them
to `grep`; a cover, not a secret. The run goes to
`~/.ryter/bench/<date-time>-<model>/` (`-2`, `-3` when the minute's name is
taken): `report.json`, `RESULTS.md`, and per task the prompt, the build mode's
events and stderr; the project copies are removed once scored. `ryter bench` has no
spend cap (since 0.56.2): the level and the models picked set its cost. `--sandbox` is
the build mode's (`workspace` on a Linux whose kernel has Landlock, else
`off`). Ctrl-C, or quitting the TUI, ends the task in progress with
everything it started and skips the rest; a task cut short, in the model's
turn or in its scoring, is not scored, and what it cost still counts. The
command exits 1 whenever the run did not go to its end. The tool comparison
stays here in `bench/compare.py`, since it depends on which other tools are
installed and how each reports its cost.

## Comparing with other tools: tasks solved per dollar

`bench/compare.py` gives the same tasks to Ryter and to the other coding agents
installed on the machine (Claude Code, Codex, OpenCode, Kilo), each in a fresh copy
of the task's project with the same brief, and scores every one by the hidden
tests. The number that comes out is tasks solved per dollar, with the cost per
solved task, the median minutes and the time-outs beside it.

```sh
python3 bench/compare.py --run ryter=anthropic:claude-sonnet-4-5 \
    --run claude=claude-sonnet-4-5 --run opencode=anthropic/claude-sonnet-4-5 \
    --budget 10 --dry-run                       # validate, print the commands, call nothing
python3 bench/compare.py --run ryter=openai:gpt-5.2 --run codex=gpt-5.2 \
    --price gpt-5.2=1.75,0.175,14 --budget 10   # the run
```

- `--run tool=model`, once per tool and model; `ryter=connection:model` names
  the Ryter connection. The same model on every tool is the fair comparison;
  the runner does not check that, the table shows what ran. Two models of
  one tool are two runs, each with its own column and directory.
- Every tool runs as you have it set up: its own login, its own settings and
  hooks. Nothing is copied between tools, and no key is read. Ryter uses the
  connection's key from your Ryter home. The scoring does not: the fixture's
  git and the hidden tests run under the same bare environment the
  reference solution was proven in (a private `HOME`, no git config, an
  offline Cargo), so nothing in your shell can pass or fail a tree for a tool.
- Each tool is run so that it asks nobody anything: Ryter with
  `--always-approve` under the `workspace` sandbox (Linux), Claude Code with
  `--dangerously-skip-permissions`, Codex with `--sandbox workspace-write`,
  OpenCode and Kilo with `--auto`. The project is a throwaway copy under `target/`.
- The prompt is one scope paragraph (work only here, no installing, no
  network, no commit) and the task's brief, which names the check to pass.
  Ryter also gets the project's run file with that check as `test` and
  `check`; the others are told the command in the brief.
- Cost is what the tool reports: Ryter's spend events, Claude Code's
  `total_cost_usd`, OpenCode's and Kilo's cost per step. Claude Code's figure is its own
  estimate at list prices, whatever the login, and the table marks it so (†):
  on a subscription nothing is billed per token. Codex reports tokens only, so a
  Codex run needs `--price model=input,cached,output` (dollars per million)
  and its cost is marked as priced from that table; OpenCode falls back to the
  table when it reports no cost (a subscription login). A task a tool could
  not price stops the run, as incomplete accounting does in live mode.
- `--budget` is dollars for the whole run, all tools together, from $0.11 to
  50. The runner stops before a task when what is left, past the reserve
  ($0.10), is under a cent; where a tool has a cap of its own (Claude Code's
  `--max-budget-usd`) it gets what is left. Ryter (since 0.56.2), Codex and
  OpenCode have none, so the per-task `--timeout` (600 s) is their only bound.
- One attempt per task, tasks in order, every tool on a task before the next
  task, so a stopped run compares the same tasks. `--level hard` (or
  `standard`) runs one level; `--task` names tasks.
- The output directory holds `report.json`, `RESULTS.md` (the table), and per
  task and run (`<task>/<tool>-<model>`) the prompt, the tool's output, stderr
  and the project as it was left. `--into DIR` runs the given tools again
  into an earlier report, replacing their results and spend once every
  fixture has been proven again; `--render DIR` rewrites its table from
  `report.json` without running anything. The published runs are under
  `docs/bench/`.

No CI job runs this, and the runner refuses to start a paid task on a fixture
whose reference solution does not pass or whose unchanged project does. The
solved tree it proves that with is removed before any tool starts. The runner
needs Python 3.12 or newer.

### An ablation: Ryter against itself

`ryter@label=connection:model` is a second Ryter arm on the same model, told
apart by its label, and `--ryter-config label=FILE` puts that file's TOML
into the arm's project config (`.ryter/config.toml`, after the cap every arm
gets alike), so one piece of the harness can be switched off for one arm and
the two compared on the same tasks, the same model and the same billing.
`bench/ablations/no-map.toml` turns the project map off. The summary's
"Median rounds" column is the tool's own count of its rounds with the model,
which is what the map is meant to save:

```sh
python3 bench/compare.py --run ryter=openrouter:z-ai/glm-5.3 \
    --run ryter@no-map=openrouter:z-ai/glm-5.3 --ryter-config no-map=bench/ablations/no-map.toml \
    --run opencode=openrouter/z-ai/glm-5.3 --level hard --budget 8
```

### The host on OpenRouter

OpenRouter serves one model from several hosts at prices an order of magnitude
apart, and chooses among them per request: on the 2026-10-26 run above every
Ryter call to GLM 5.3 was served at $2.10 per million input tokens and every
OpenCode call at $0.08, on the same account, with neither tool asking for a
host. A cost column on OpenRouter therefore compares tools only when every
run was served by the same hosts. The table says which hosts served each run
where the tool names them (Ryter's spend events do), and the way to pin
Ryter's is a `routing` table on the connection in your `~/.ryter/config.toml`
(see the guide's *Which host serves you on OpenRouter*), or in a labelled
arm's `--ryter-config` file with the whole connection row. The arm's file is
the project's own, so its table wins over the rules saved from `/provider`
(`~/.ryter/routing.toml`), which in turn win over `~/.ryter/config.toml`;
the hosts line under the table shows what the pin did. A row in the
arm's file without a `routing` table leaves the saved rules alone. Pin the other
tools by their own settings before reading their dollars against Ryter's;
OpenRouter's `:floor` suffix on a model id (`opencode=openrouter/z-ai/glm-5.3:floor`)
is the cheapest host for any tool that passes the id through.

## Recorded live result

The October 2 acceptance run, made on 0.12.0 with four modes: six of ten implementations passed hidden checks, five
completed with both verification modes passing, and three incorrect
implementations received false passes from each mode. The authorized $5 run
recorded $0.418755831. That run had an audit phase; since 0.56.2 the benchmark
runs two phases, plan and build. No live calls run in CI.

`completed` measures hidden acceptance; `flow_completed` additionally requires both
phases to exit successfully. Recalculate an existing report
without executing commands or calling a provider with
`python3 bench/run.py --rescore PATH/report.json --output NEW_REPORT.json`.
