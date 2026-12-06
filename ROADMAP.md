# Roadmap

History of Ryter's releases. **Open work lives on codevault as issues** (`zypher-systems/Ryter`): the `1.0` milestone is what 1.0 means, one issue per item, and `Later` holds what nobody has scheduled. This file no longer lists open work.

## What 1.0 means

Rewritten 2026-11-26 (`DECISIONS.md`, "A coding harness, not a budgeting machine"). Ryter is a coding harness: the work goes to speed, accuracy and stability. 1.0 is a gate, not a count: when every issue in the `1.0` milestone is closed, the user decides whether to release 1.0.0.

1. **Two modes and auto.** Plan and build only; the budget's limits, the audit and the scribe are removed (#122, #123). Auto mode moves between plan and build on its own (#129). Cost is still priced on every call and reviewed on `/spend`.
2. **The harness does work at once.** Independent tool calls run together (#125), `read_file` takes several paths (#126), several edits in one call and a patch across files (#127), a todo tool (#128), the scout in build mode and several at once (#130), steering a running turn (#131), `CLAUDE.md` and `~/.claude/skills` read (#121).
3. **Speed, accuracy and stability are measured.** The bench's hard level, with thresholds the user sets (#132); a test suite that passes every time (#124).
4. **A normal build asks for nothing.** Only deleting, discarding work in git, publishing or leaving the machine, writing outside the project, scratch space and home, and the project's `.env` ask; the user's real sessions replayed through the gate say so (#133).
5. **Setup works the first time** on Linux (closed 2026-10-14), macOS (#135) and WSL2 (#136).
6. **Ryter touches only the project it was started in,** and says what it set up (#133 counts unasked commits).
7. **The screen never lies,** and **no known data-loss or wrong-number bug is open;** the guide matches the release. Provider proof per built-in wire (#134).
8. **What 1.0 writes, 1.x reads.** Done 2026-10-30: schema marks and `fixtures/persisted/`, a folder added at every release.
9. **The last real run** by the user on the candidate, both OSes, plan, build and auto (#137).

The list it replaces (2026-10-04, revisited 2026-10-29) had nine items, among them "cost is predictable" and "the week's decisions stay made" (two rows, the audit by checkpoint, no delegation, run-until-done after 1.0); both are gone with the 2026-11-26 decision. It is in git history.

## Documented limits

Limits by decision, not work to do. Each is said in the guide.

- Sandbox profiles: under `workspace` or `read-only` the home folder is shut at the system level, so `cargo install` or a tool writing `~/.config/<name>` on first run fails. The sandbox stays off by default and is a Linux filesystem-only second layer; `ryter doctor` says what it covers.
- Root: programs that run a text of their own are refused by name (`runs_a_text`), and a name on no list gets through. Every root command is behind a card and the user's password.
- Writing a key-named file to scratch space (`touch /tmp/tls_test.key`) is refused as naming a secret.
- Compaction writes no summary: the extract is what was said, held to a tenth of the window. Kept deterministic: an invented summary could drop a constraint.

## Done

### 0.61.3 — The window names each mode's model (2026-12-06)

Released 2026-12-06 (PR #197, two rounds: Security approved both; the Release gate's round-1 finding, that a chip pick refused by the bridge left the page's per-mode table cleared, and its nit on tests were fixed in `02a6f91`, and both approved it). With a model per mode, the window labels each reply and the chip with the working mode's model, the chip makes every mode follow as the TUI's `/model`, the context gauge is read again after turns, mode changes and model lists, and dotted paths keep their dot. Found while retaking the README's screenshots, which now show the TUI and the window (`docs/screenshots/stage.py`, `stage_gui.py`). Tasks #195 and #196 (reports #193, #194), milestone 0.61.3, release notes `docs/releases/v0.61.3.md`.

### 0.61.2 — Auto by default (2026-12-03)

Released 2026-12-03 (PR #188, four rounds, all on the migration of the old saved plan: Security's silent-switch finding brought the one-time notice and the plan fallback for a bad value; the Release gate found that the example Ryter writes to `config.toml` carried the old plan line too, and that the notice could fire in a session not in auto; both approved `01401b1`). A new session opens in auto, in the TUI and the window; `Tab` goes plan, build, auto. The setting is saved as `[ui] start_in` (`DECISIONS.md`, 2026-12-03). Task #187, milestone 0.61.2, release notes `docs/releases/v0.61.2.md`. Follow-ups #190 and #191.

### 0.61.1 — The window's design polish (2026-12-03)

Released 2026-12-03 (PR #185, two rounds: Security approved both; the Release gate's Esc-on-the-rail finding and three minor points fixed in `019dd25`, both approved it; its round-2 nit is #186, Later). A design council (Codex, Grok, OpenCode) passed the window in round 3 at 9/10/10, and the owner approved the design. Task #184, milestone 0.61.1, release notes `docs/releases/v0.61.1.md`.

### 0.61.0 — Ryter in a window, installed and updated with the TUI (2026-12-03)

Released 2026-12-03 (PR #182, two rounds: Security approved both; the Release gate's four findings fixed in `08cf63d`, both approved it). Carries 0.60.1, which was merged to main but never tagged. The work is in milestones 0.60.1 and 0.61.0 and the release notes, `docs/releases/v0.61.0.md`.

- **The window (`ryter-gui`)** on Tauri over `ryter-app`, with every TUI command, Changes, Commit and Settings (0.60.1).
- **It installs (#180):** a signed glibc archive in each release, install.sh installs both programs with a menu entry (the TUI alone without a desktop session), `ryter update` keeps both current, and a project chooser when started outside a project.
- **Open:** #183 (duplicate project folders in the chooser), #181 (a flaky timer test).

### 0.56.4 — The shared app crate, and the dependency audit (2026-12-02)

Released 2026-12-02 (PR #172, one round: both approved `c40ef8c`; the notes after went in without review). dev's two patches since 0.56.2, built and signed by codevault's release workflow and published the same day. The work is in milestone 0.56.4 (2 issues) and the release notes, `docs/releases/v0.56.4.md`.

- **A GUI beside the TUI, step 1 (#168):** session start, the worker and the inbound MCP host moved into `ryter-app`; the TUI runs on it unchanged. The user's choices: Tauri for the GUI, the 2026-12-02 mockup canvas as its direction, and the work after this release (#169, #170, milestone 0.57.0).
- **Dependencies (#171):** `ed25519-dalek` 3 (`curve25519-dalek` 5.1.0, RUSTSEC-2026-0620; stable builds never affected), `pin-project-lite` off a yanked release.

Open after it: the README check still runs when `README.md` changes (the user's rule is no CI for documentation; their call pending); review agents re-review documentation-only commits until codevault#235; the GitHub mirror is still not set up.

### 0.56.2 — Auto mode, tools at once, the todo list, steering, and no spend limits (2026-11-27)

Released 2026-11-27 (PR #165, five rounds: both rejected `19cad38`; Release gate approved and Security rejected `0e5d921`; both approved `0d29465`; after the live test's change to auto mode, Security approved and Release gate rejected `068b465`; both approved `0f2b2e1`; the notes after went in without review). Everything in dev since 0.47.0, the patches 0.47.1 to 0.56.2, built and signed by codevault's release workflow and published the same day. The work is in milestone 0.56.2 (20 issues) and the release notes, `docs/releases/v0.56.2.md`.

- **The direction of 2026-11-26** (a coding harness, not a budgeting machine): no spend limits (#122), two modes (#123), read-only calls at once (#125), several files in one read (#126), several edits in one call and a patch across files (#127), a todo list (#128), auto mode (#129), the scout in build mode and several at once (#130), steering a turn (#131), Claude Code's rules and skills (#121).
- **Measured and tooled:** the bench's stability figure (`--repeat`, #162), the gate replay corpus's draft script and replay test (#164).
- **Fixes:** keys typed under a question card (#160), the rail's one count of the plan (#161), a provider's error page on one line (#157), a linked `RYTER.md` written through (#163), the intermittent core tests (#124), `url` 2.5.9 (#155); the removed features' design documents deleted (#159) and the README's screenshots retaken (#158).
- **From the reviews:** a refused patch puts back only what it wrote, measured at the write, leaving a file changed since (by the user, a hook) as it is; a `RYTER.md` that is Claude Code's file too is read and never written; the write-through keeps the file's permissions; the persisted fixture holds the todo list and auto mode; auto mode's edits without a list are bounded at twelve rounds.
- **From the live test** (DeepSeek 4.1 Flash, about $0.03): auto mode's no-list deadline counts idle rounds in a row, a round that changes files starting it again; the first auto run had been stopped with its change made and tested.

Open after it: the GitHub mirror is still not set up (codevault lists no push mirror), so Ryters before 0.44.5, which read GitHub's releases, are not offered it; the provider proof by hand was run on OpenRouter (DeepSeek) only, not on Anthropic, OpenAI or SpaceXSI (#134); the corpus script's redaction notes (#166); the 1.0 thresholds and paid bench run (#132); macOS and WSL2 hand passes (#135, #136, #156).

### 0.47.0 — Modes, a budget that asks, and releases from codevault (2026-11-11)

Released 2026-11-11 (PR #118, three rounds: both rejected `545c179`, one approved and one rejected `84339e3`, both approved `d3f76ef` with no findings; the notes line after went in without review). Everything in dev since 0.44.3: the move to codevault (0.44.4 to 0.44.6) and the five patches that followed the 2026-11-11 review of the budget and the screen (0.45.0 to 0.47.0; the reasons are the DECISIONS entries of that day). The first release built, signed and drafted by `.codevault/workflows/release.yml`.

- **CI and releases on codevault.** `ryter update`, the launch check and `install.sh` read codevault's releases; Linux on x86_64 only, and 0.44.3 stays the last release with arm64 Linux and macOS builds. `rustix` 1.1.6 for RUSTSEC-2026-0486.
- **The budget asks** (0.45.0): in the TUI a card at the budget, `Enter` one budget further, `n` stops the turn; `Esc` no longer locks a budgeted session; a new session reads `$0`; a dearer OpenRouter host is said once. Headless and the bench still stop and exit 3.
- **What a budget is counted over** (0.46.0): one message, the session, the project's month, all asking with the same card; `/budget N` typed is for the session; the warning level is said once.
- **One pass for consistency** (0.46.1): the permission card is given the command whole and shows it once, wrapped; one line gauge; a figure on the rail once; three panel widths, none over the prompt.
- **Wording** (0.46.2): `asks when risky`, `rail`, `web tools`, `$`, `set`.
- **A hat is a mode** (0.47.0): on the screen, in the messages, for the model and in the guide; `--hat`, `[hats.*]`, `hats.toml`, `start_hat` and saved sessions still load.
- **From the reviews** (PRs #119 and #120): the commit draft's digest leaves the mode's note out; a changed budget drops the yes given past the old one; a draft before a session's first message is held to the month's budget; `start_mode` beside `start_hat` loads; the card says where a command past 20,000 characters is cut; a budget set again on the screen drops the yes on the screen and in the agent alike.

Open after it: **the GitHub mirror did not receive this release.** On 2026-11-11 after publishing, the mirror's `main` was still 0.44.3, it had no `v0.47.0` tag, its `dev` was the commit of 2026-11-07, and codevault listed no push mirror for the repository. A Ryter from before 0.44.5 reads GitHub's releases, so until the mirror carries 0.47.0 with its files those installs are not offered it, and the release note's line about the mirror is not yet true. Also open: the provider proof by hand was not run for this release (no live turn on Anthropic or OpenAI with this build; OpenAI and SpaceXSI never); the month's budget across real sessions of one project is untried; a no on the budget card while `/commit` drafts reads "couldn't draft a message: stopped at the month's budget…" (the reviewers' note, left); and what the review of the screen left (the edit card's repeated path, a monthly figure per project from the screen, the guide's prose).

### 0.44.3 — A new plan file takes its name in one step (2026-11-08)

Released 2026-11-08 (PR #112, one round: both approved `e1a4fd1` with no findings; the notes line after went in without review). Cut for the macOS failure of `plan::tests::two_savers_never_take_the_same_name` (201 files for 200 saves, once), which did not come back in 760 rounds on `macos-latest`.

- **A new plan moves into place with a rename that refuses a taken name** (`renameat2(RENAME_NOREPLACE)` on Linux, `renameatx_np(RENAME_EXCL)` on macOS), so it never has two names; the link and removal remain only where a filesystem has no such rename.
- **The temporary name is removed once**: a failed link no longer removes it a second time, which could hit another save's.
- **The concurrent-save test names any extra file**, and a new test covers a free name, a taken one, a link at the name, and no temporary file left.
- Open: where a filesystem has no exclusive rename, a failed removal can still leave a temporary file (not retried, by decision). The provider proof by hand was not run for this release; OpenAI and SpaceXSI still owed.

### 0.44.2 — Compaction holds its size (2026-11-07)

Released 2026-11-07 (PR #111, two rounds. Round 1: both rejected `7d90dac`: a cut added its seven-byte marker past its limit, so a 601–606-byte note came back longer and the size kept underflowed, a panic in debug; the fold read any `assistant:` after a blank line as a new message, so a user's pasted conversation lost its tail to a note; the file list was held by count and long paths took the whole extract; 0.44.1's plan note was glued to the last message; "and N more" drifted. Round 2: both approved `f31f33c`; the notes line after went in without review on the user's ruling). Found by the state-of-the-harness review the user asked for the same day.

- **The extract is held to a tenth of the window** and the last one folded in, not copied: pass 50 of a 200k session used to leave 170k tokens, over the 85% line, until requests were refused.
- **Notes go before the user's words**, cut then dropped, oldest first, with a count of what was left out; each line of a message is indented so a quoted label is never read as one.
- **Older call arguments are shortened** like older output (a `write` carried its whole file every round), in `tool_calls` and the Messages echo, keeping the path.
- **Only the user's messages count as turns kept**; the hat's note is named, not copied; the files touched take at most a quarter, the rest "and others".
- Open: a 0.44.1 extract whose user message quotes `assistant:` splits once on the upgrade fold. The macOS-only `plan::tests::two_savers_never_take_the_same_name` failed once on a push run; fixed in 0.44.3. The provider proof by hand was not run for this release (the user went straight to tag and publish); OpenAI and SpaceXSI still owed.

### 0.44.1 — Four distros: a missing git said, the card's stakes, the system's programs listed (2026-11-03)

Released 2026-11-03 (PR #110, four rounds. Round 1: both rejected `a349abf`: the card's "only reads" took every read-only program, `yq -i`, `fd -x`, `rg --pre`, `sort --compress-program` and a wrapper's write among them; `ls -R` and `du` walked into the kept `/usr/local/etc` and `/usr/local/share`; a checkpointed audit got the build hat's listing. Plus one found on the way: a link out of `/usr` (Debian's `/usr/lib/ssl/certs` into `/etc`). Round 2: a shortened long option (`ls --recurs`) passed; options now count only written out. Round 3: a wrapper's `--` ended the option check; the lister must be the command's first word. Round 4: both approved `0ed633b`.) Cut from driving 0.44.0 in the user's distroboxes: Debian 13, Arch, openSUSE Tumbleweed and Ubuntu 24.04.

- **A missing git is said as missing.** `git::repo_state` tells a repository, none, and no git apart; `/undo`, `/storage`, `/changes`, the audit and the build turn's notice (once a session) say "git isn't installed here".
- **The card says what is at stake.** "only reads · changes nothing" for plain readers written first; no `/undo` promise where no checkpoint can be taken.
- **The build hat lists the installed programs unasked** (the user's ruling): `ls`, `stat`, `readlink`, `realpath`, `test`, `du` under `/usr`, `/bin`, `/sbin`, `/lib*`, judged by where each path leads, options known and whole, no wrapper. Replay of 1,439 real commands: no verdict changed.
- **Bare `test*.py` files are a unittest suite**; rates keep four places; doctor's price check and the trust card (hooks are commands) say what they mean.
- Open: the plan, audit and scribe hats still refuse every read outside the project. Seven intermittent `ryter-core` failures were seen once in the full check (and by both reviewers on first runs), unidentified and not reproduced in 20 runs; the check now keeps each test log. The OpenAI and SpaceXSI provider proof is still owed.

### 0.44.0 — Mixed-language projects and storage cleanup (2026-11-02)

Released 2026-11-02 (PR #109, five rounds, most on what a test command reaches. Round 1: both rejected `dc71527`, eight findings: a symbolic ref under `refs/ryter/undo/` made a cleanup delete the branch it pointed at; a Node workspace's own `test` script hid its members; Cargo membership was guessed rather than read as cargo reads it; `python3 -m unittest` was proposed where it collects nothing; a word naming a folder counted as running it, and `--prefix` was not followed; a `./web/…` path was dropped by narrowing. Round 2: both rejected `8dfe68b`: `cargo test --workspace` was read as a pick of some packages, a `[workspace.dependencies]` path counted as a member before any member used it, a filtered hand-off counted as every member. Round 3: one approved, one rejected `0848a91` on `--filter-prod`, past a list of selectors; a hand-off is now whole only when every option is on a list known to keep it whole. Round 4: one approved, one rejected `b46cad9` on a quoted `"--filter=a"`; the root script is read as shell words. Round 5: both approved `e1a85de`.)

- **Mixed-language projects (G11).** Every manifest at the top and three folders down is a part of the project; nested commands run as `cd web && …` and narrow in their folder; the card and a whole `test` run say what the commands reach and what they may leave out. Workspace members are read as each tool reads them (Cargo's members, excludes and inherited path dependencies; a Node root's script handing the run on), and package picks are read per tool.
- **Storage usage and cleanup (G17).** `/storage` (also `/cleanup`) shows the project's sessions, recovery copies and checkpoints with their size and age, and three cleanups, each previewed in full before a yes: checkpoints no session reaches, sessions unused for 7 to 180 days with the checkpoints only they reach, and recovery copies. A checkpoint any session in the home names, one made in the last day, and `review`/`now` stay; only refs under `refs/ryter/undo/` are removed, symbolic refs never followed, and Ryter does not run `git gc`. `ryter storage` prints it and removes nothing.
- **Hooks.** A hook that exits 126 with `Text file busy` naming its own program is started again, up to four times (under CPU load, 2 failures in 25 runs before, 0 in 30 after).
- `fixtures/persisted/0.44.0` added. The release went out without the OpenAI and SpaceXSI provider proof, by the user's choice (Now, step 5).
- Open: listed under Next, "From 0.44.0".

### 0.43.1 — The session store, and two gate gaps closed (2026-11-01)

Released 2026-11-01 (PR #108, two rounds. Round 1: both rejected `490a016`: the store's freshness check was a length taken after this instance's own append, so rows another Ryter had appended unseen became known and the next compaction dropped them, and a rewrite of the same number of bytes passed as this instance's own; one review added `-c` glued to a substitution and an alias body supplied through `--config-env`. Round 2: both approved `9fa1c50`.) Cut from an outside review of dev the day after 0.43.0, which reproduced the two gate gaps that release's reviews had left and two session faults older than any release.

- **The file is the session.** Each instance keeps the transcript's length and a hash of its bytes, taken under the lock; every write checks it first. An append takes in what another Ryter wrote since (own rows in front: the rest join memory; otherwise memory follows the file); a rewrite keeps a tail appended behind it and refuses when the file is not this instance's own in front. Two Ryters interleaving one conversation is still not a thing that works; neither loses the other's words. `DECISIONS.md` 2026-11-01.
- **Session files are private.** Folders `0700` and logs `0600` by mode, at creation and at a creating append; an older session's tightened on open, best effort.
- **The gate.** A `git` option before the verb that the gate can't read (`-c $(x)`, `-c$(x)`, `-c $v`, `--git-dir=$d`) is refused as a verb it can't read is; `--config-env` with an `alias.*` key is refused on sight; `set` with positionals is found past `builtin`, `command`, `time` and an assignment prefix. Replay of 1,573 real commands and the 229 review commands: no verdict changed from 0.43.0.
- Open, from the reviews: git's `GIT_CONFIG_COUNT`/`GIT_CONFIG_KEY_0`/`GIT_CONFIG_VALUE_0` environment can install a `!` alias too; that path asks in the build hat today (an environment assignment before `git`), and a refusal on sight of an `alias.*` key there would match `--config-env`. Left from 0.43.0: a reader handed a whole substitution passes under the standing ruling; the card and the tool row drop a tab in a command's display. Next: the two feature patches, mixed-language command discovery (G11) and storage usage with a cleanup preview (G17).

### 0.43.0 — The gate reads what is written (2026-10-31)

Released 2026-10-31 (PR #107, eleven rounds, the most of any release; `DECISIONS.md` 2026-10-30 to 10-31 holds each round. Rounds 1 to 7 worked out what bash makes of a value, operator by operator, and each round's fix was a new way to be wrong; round 8 removed that reading for one rule, that what makes something else of a name is refused and the model writes the value out; rounds 9 to 11 made the words the gate judges the words the shell is left with: a word that may come to nothing, pieces of one glued to text, a `{a,b}` list written out, `$'…'` as the quote it is, and then a git verb the gate can't read refused as a program it can't read is. Both reviews approved `a9a0900`; one rejection was withdrawn by its author.)

- **Steps 1 to 7 of the path to 1.0**, as the Now list had them: the audit's rollback keeps your edits, a routing save applies whole or not at all, project memory shared out, the `for`-loop ruling, provider proof on recordings of Anthropic's and OpenRouter's own bytes, the small truths of `/budget`, `/context`, `/sessions`, MCP limits, the root listing refusal and `ryter doctor`, and the schema mark with `fixtures/persisted/`.
- **A dropped stream is an error**, and the project map's first line is `./ (name)`: both found by the provider proof.
- **OpenRouter's reasoning goes back within a tool call.**
- **The gate.** The commands hidden behind a quote or a `#` in `${…}`, `$(…)` and backticks are seen, in every release before this one they were not. Making something else of a variable is refused (`${f%.txt}`, `f+=x`, `B=$A`). A word that may come to nothing is judged without it; a `{a,b}` list is written out first; a git verb the gate can't read is refused and an argument it can't read asks where a flag would change the verdict; `set -- …` is refused. 229 commands the reviews named: 106 stricter than 0.42.0, none looser; the 1,573 real commands' verdicts unchanged but one (a `cd` on a substitution, Ask to AskOutside).
- Open, from the reviews, pre-existing and 0 real uses, for the next release: `git -c $(…) verb` is not read, so a `-c` value that is a whole substitution can name a program the plain form refuses; `set -- …` behind `builtin`, `command`, `time` or an assignment prefix is not refused. Left by the user's ruling, stated in `DECISIONS.md` 2026-10-31: a reader handed a whole substitution (`cat $(…)`) passes, as `cat $f` does, the sandbox holding it; git's refused-on-sight flags are read only as written. Also left: the card and the tool row drop a tab in a command's display; the `{,sudo}` refusal shows the generic text, not the sudo hint. Owed from this release's notes: OpenAI and SpaceXSI live (the user's key), the hand passes (step 9), the gate replay fixture (step 4).

### 0.42.0 — The host on OpenRouter is the user's choice (2026-10-28)

Released 2026-10-28 (PR #106, three rounds. Round 1: one approved; the other rejected on four: a clear on the screen saved as no entry, so a `config.toml` table came back on the next launch; the worker's `SetRouting` left the agent's own config copy stale, so a hat or the scout on another connection kept the old rules; the refusal said to loosen the rules in `config.toml`, which the screen's file overrides; a bench arm's `--ryter-config` routing table lost to the screen's file. Round 2: one approved; the other held one: the project-pin fix kept a project's table only when its value differed from the home file's, so a pin restating that choice lost and a row without the key read as a clear. Round 3: both approved on `8c7e9e7`.)

- **Routing rules on the `/provider` screen.** `r` on a row OpenRouter serves opens a form of every field of OpenRouter's `provider` object, grouped as order, offer, speed and price, a line under the focused row saying what it does; `^s` saves to `~/.ryter/routing.toml`, the row says the rule in a word, the live provider is rebuilt so the next call carries it, and a clear is saved as an empty table so it holds. The same table in `config.toml` works and the screen's file lays over it; a trusted project's own table lays over both, counted by the presence of its `routing` key. The host that served each call is read off the stream and kept on the spend record: `/spend` rows per connection and host, `ryter spend` via host, the bench table's hosts line. A routing refusal is said as the funnel step it stopped at. `DECISIONS.md` 2026-10-27.
- **Columns that stay put.** The table widget measures every row and draws the window, so `/models`, `/sessions` and the bench's model picker keep their columns still while scrolling or searching.
- **Compare ablation arms.** `ryter@label=connection:model` and `--ryter-config label=FILE` in `bench/compare.py`, a "Median rounds" column, `bench/ablations/no-map.toml`. The map measured on GLM 5.3: on 7/10 at 99 calls, off 6/10 at 156.
- Open, from the reviews: a hand-edited empty percentiles table goes out as an empty object; a key that cannot be re-resolved on `SetRouting` leaves the old provider until reconnect; the routing refusal can be explained twice in one notice; the project file is parsed a second time for the routing key scan; a project connection row without a `routing` table and nothing saved from the screen drops the home `config.toml` table with the replaced row; `is_openrouter` matches any base URL containing `openrouter.ai`. Open besides: the `/models` picker cannot choose a `:floor`/`:nitro` id; `ryter connections` does not show routing; the first person to use the routing screen found it somewhat confusing. Next was to be the Windows build; decided against a native port on 2026-10-28 (Windows means WSL2; see Later and DECISIONS).

### 0.41.0 — The project's verbs as tools (2026-10-25)

Released 2026-10-25 (PR #105, five rounds, all but the first's approval on the narrowing of a test command. Round 1: one approved; the other rejected on five: a script stem cut at the first dot, a test folder the command itself named kept beside the file, `go test` dropping every `./` word, `1 error` and `N failing` read as an empty run, a formatter's changes lost on a non-zero exit. Round 2: one approved; the other held four: the package after `-args`, a whitespace split of quoted values and unlisted Go booleans, a quoted folder kept, an unknown flag before a folder handed the test file as its value; then a macOS-only failure of the make-file probe on a case-insensitive filesystem. Round 3: one approved; the other held two: a flag's value spelt `-args` taken as the separator, and the rebuilt line single-quoting `"$VAR"` and assignment prefixes so bash no longer expanded them. Round 4: one approved; the other held three: a positional word the shell expands kept beside the file, the same word dropped from `go test` with the packages, a `$(…)` inside `${…}` cut at the inner `}`. Round 5: both approved on `852d590`.)

- **Project verbs as tools.** `test` runs the run file's test commands and, given `filter` or `files`, narrows the run with the runner's own flag (cargo test, pytest, go test, jest, vitest, mocha, bun test, through npm/pnpm/yarn scripts and uv/poetry/python -m), says the command that ran, what the run does not cover and that the whole suite has not run, and refuses to run a command whole under a narrow name. `build`, `check`, `lint` and `format` run the run file's new `build`, `lint` and `format` commands and its check, coming back as the check's report or, for `format`, the files it changed by content, which count as the round's edits; `format` is the build hat's alone. A bare `test` in the build hat runs the edited files' tests first and the whole suite only once those pass. With no run file, a verb reads the manifest at the root and puts the commands it found on the approval panel; a yes saves them and the verb runs in the same call. All driven in the TUI.
- **Ten hard bench tasks.** Six more at `level = "hard"`, two per language: `config-interpolation` and `rate-limiter` (Python), `rust-lru-ttl` and `rust-glob` (Rust), `ts-json-patch` and `ts-cron` (TypeScript), each with a reference the runner proved (the baseline fails the hidden tests, the reference passes everything). Ten at each level, so a solve-rate step is ten points.
- **Narrowing, as the reviews left it.** A command is split as a shell splits it, each word going back as written and only Ryter's own words quoted; a flag's value is kept by per-runner lists, a folder the command names gives way, a path that is not a folder here, a word the shell expands, a script that names paths, and an unknown flag before a folder are refused rather than guessed. `DECISIONS.md` 2026-10-25.
- Open, from the reviews: a repo with both `Cargo.toml` and `package.json` detects the Rust verbs only; when no test shares the source's directory, every same-stem test in the tree runs; `$((…))` is depth-counted, so a mis-scoped one refuses rather than mangles; `lint` and `format` are not scoped to files; cargo files map to `-p` only. Next: the user's live run at the hard level on their model and budget, then the published table.

### 0.40.0 — Fewer redos: six changes to what the model is handed and held to (2026-10-25)

Released 2026-10-25 (PR #104, four rounds. Round 1: both rejected, on a shared defect, the decisions file's 6,000-byte cut at a raw byte index that would have panicked the prompt on every turn, and on three more: the command capture dropped a long test run's middle before the digest saw it, `/new` kept what the old session had read, the scout's reads counted as the hat's. Round 2: one approved; the other held four from a round-1 comment the first reply had missed: the totals the row reads were the first eight, `--show-output` blocks of passing tests counted as failures, signatures kept default values and the map read paths the gate holds secret, a read past the end counted as a read. Round 3: one approved; the other held the per-harness `failures:` lists under `--no-fail-fast`. Round 4: both approved on `855abe6`.)

- **A test run reaches the model as its failures.** `crate::failures` reads cargo test, go test, pytest, unittest, jest, vitest and mocha for each failed test with its assertion and where, and the runner's totals; used by `run_project test`, the check after edits and a cut `bash` output. The capture while a command runs is a megabyte, so the middle is seen; the tool result is cut after. `DECISIONS.md` 2026-10-24.
- **The project map.** Folders and the signatures of Rust, Python, TypeScript, JavaScript and Go files at a session's first turn, for the model and the scout; default values redacted, paths the gate holds secret neither read nor named, `[map] chars` (12,000) bounding it, held for the prompt cache and remade on compaction. `DECISIONS.md` 2026-10-24.
- **Decisions beside the plan.** `record_decision` records the choices made in the work under `## work` in `.ryter/decisions.md`, no plan needed; every hat is shown the file's entries, the audit's brief points at them. `DECISIONS.md` 2026-10-24.
- **Ryter's own notes on the project.** Commands and how they went, with durations and the runners not on this machine, and the last five sessions, written by Ryter into `projects/<slug>.observed.json` in its home and shown to the next session; a command carrying a secret is not noted. `DECISIONS.md` 2026-10-24.
- **A rewrite needs a read.** `write` over an existing file is refused unless the model has read it as it is now (never read this session, `/new` included; changed since; the scout's reads do not count; a read past the end is not a read). `DECISIONS.md` 2026-10-24.
- **Done means checked.** In the build hat a turn does not end on "done" while the run file's check fails: the failures go back up to `[limits] check_rounds` (3) times, a `Blocked:` line ends the turn and is shown, a check that cannot run here is not held, the gate is unchanged. Agreed to these lines 2026-10-25. `DECISIONS.md` 2026-10-25.
- Open, from the reviews: a TypeScript generic default (`f<T = string>()`) stays in a signature, being a type; a cargo output cut before any `failures:` list counts a passing test whose stdout says `panicked at` as a failure; a failure in the elided middle of an output past the megabyte capture is still missed; `-p` is not read as a password option when a command is noted. Next in the "fewer redos" line: project verbs as tools, diff-scoped tests first, and the hard bench level grown so a solve-rate change shows.

### 0.39.0 — The bench in the binary, models compared head to head, four hard tasks (2026-10-24)

Released 2026-10-24 (PR #103, six rounds. Rounds 1 and 2: both rejected on the bench's process lifecycle and its isolation — a paid child orphaned on Ctrl-C or quit, tool process groups outliving the hat, hidden tests scored unsandboxed and written through a model's symlink, the tests greppable in the binary, the bench rewriting the default connection, a `setsid` orphan that could read the tests as they landed. Rounds 3 to 5: one approved and one rejected each time, on the next hole in the same mechanism — an environment mark defeated by `env -u`, a timeout dropping the leader's verdict and macOS having nothing to guard the tree with, then the hat able to kill its own guard with a signal and a stop that stopped one model only. Round 6: both approved on `83767fa`.)

- **`/benchmark` and `ryter bench`.** The fourteen tasks ship in the binary (`crates/ryter-bench`); the form takes a connection, models from a priced list, a level, a budget and the sandbox; each task runs in a fresh copy under the build hat as its own `ryter` process with its own cap, asking nobody; the hidden tests are copied into a copy of the model's tree and run under the same sandbox in a bare environment. `~/.ryter/bench/<date-time>-<model>/` holds `RESULTS.md`, `report.json` and the logs. Second on the "to be noticed" list. `DECISIONS.md` 2026-10-23 and 2026-10-24.
- **Several models in one run.** Each model runs the same tasks in turn with the budget to itself; the finish ranks by solved then cost with the unsolved tasks named; `-m` repeats and `-m connection=model` seats a model elsewhere. The bench stays head to head: no ranking by language or task kind.
- **Four hard tasks.** `expr-precedence`, `migrate-dependencies`, `rust-csv-borrow`, `ts-debounce`, each turning on a rule the brief states and the visible tests leave alone; `--level hard` on every runner. Kimi K3.1 Pro solved all four for $0.28 on 2026-10-23 after the briefs were sharpened twice.
- **What the reviews built.** The build hat runs under `ryter bench-lead`, a hidden subcommand that is a Linux child subreaper and ends the whole tree when the hat ends or the runner lets go; a tree that could not be emptied, or a guard that ended without an exit code, is a task unscored and the run and comparison stopped; `ryter bench` is itself a subreaper and ends what a lost guard left behind. The Landlock sandbox scopes signals on Linux 6.12 and later for every sandboxed run, so a sandboxed command cannot signal Ryter, the guard or the user's other processes. The bench is Linux-only: macOS refuses `kqueue`'s `NOTE_TRACK` and has nothing to guard with (under Next). tokio 1.53.1 → 1.54.1 for RUSTSEC-2026-0386.
- Open, from the reviews: `end_orphans` counts what it found and drops whether the tree emptied, so the "N processes ended" line can overstate when the kill loop gave up; the guide's `/benchmark` paragraph describes `ryter bench`'s cleanup where the TUI says to end what was left by hand; with the sandbox off the start-of-run note does not say the runner itself is killable; CI's Ubuntu kernel may lack signal scoping, so that layer rests on the probe, the detection tests and the local drive; the bench thread's done-regardless send on a panic; the panel's hardcoded 600 s; the benchmark panel missing from the width-stress list; the followed run's level label and "model N of M" ordinal; `git status --porcelain` rename parsing; `untrust` swallows its write error; an unreadable `/proc` reads as an empty tree; `Guard::saw` is a vestige. Also open: the rest of the "to be noticed" list (Windows and macOS first-class, run-until-done for an approved plan, an editor surface), the scout's seat and answer, the check measurement, `/sessions` columns, mouse selection untried by a person.

### 0.38.0 — Tasks solved per dollar, changes dropped one at a time, a first run that opens `/provider` (2026-10-23)

Released 2026-10-23 (PR #102, three rounds: one review approved every round; the other rejected twice, first on six defects — a hunk drop of a symlink writing through to the file it points at, a non-text file shown as every line removed, a drop with no model connected promising `/undo` it could not keep, and in the runner two models of one tool sharing a directory, an allowance under half a cent written as a cap of zero, `--into` stripping a report before proving the fixtures, and the hidden tests scored with the caller's environment; then on two more — a committed file that is not text read lossily and taken apart, and the documented $0.11 budget floor never starting a task in floating point; all fixed, both approved on `6d7508c`).

- **Tasks solved per dollar.** `bench/compare.py` runs the bench's ten tasks through Ryter and the coding agents installed on the machine (Claude Code, Codex, OpenCode, Kilo), same brief, same fresh project, each run so that it asks nobody anything, scored by the hidden tests under the isolated environment, costed by each tool's own report, one budget for the whole run. Published: Opus 5.5 on Ryter, Claude Code and OpenCode (`docs/bench/2026-10-22-opus-5-5.md`: all ten solved by all; Ryter $0.73, OpenCode $1.17, Claude Code $2.42 by its own estimate; a second pass within three percent) and Mistral Large 4 through OpenRouter against OpenCode and Kilo (`docs/bench/2026-10-22-mistral-large-4.md`: nine of ten each; Ryter $0.30, Kilo $0.41, OpenCode $0.52), with the numbers in the README. First on the "to be noticed" list. `DECISIONS.md` 2026-10-22.
- **`/changes` drops one change at a time.** A file's diff is shown change by change, `←→` picks one, `x` drops it alone after the one question, `X` is the whole file; with a model connected `/undo` brings it back, and without one the chat says the drop was not recorded. A link, a file that is not text, a binary or a file that is gone is not taken apart: `x` there asks about the file. Third on the list. `DECISIONS.md` 2026-10-23.
- **A first run with no key opens `/provider`.** No key on any connection: the TUI opens the provider list by itself with a line saying pick one, press `k`, paste the key, or export a well-known variable. The user's addition to the list. `DECISIONS.md` 2026-10-23.
- Open: harder bench tasks, since a current model solves these ten (the user does not want a Codex row); the `/changes` hunk index is applied to a fresh read, so a file or `HEAD` changing while the question is pending could shift it (the panel reloads on `Reverted`, `TurnFinished` and `Checkpoint`); a drop with no model connected has no checkpoint at all; the rest of the "to be noticed" list — Windows and macOS first-class, a run-until-done mode for an approved plan (needs the gate ruling), an editor surface over the MCP socket.

### 0.37.0 — The scout and the check after edits (2026-10-22)

Released 2026-10-22 (PR #101, three rounds: one review approved every round; the other rejected twice, first on four defects — the scout's spend moving the context ring, the resumed size and the last reader; a failed scout request ending the hat's turn; Esc leaving the check's row running; the automatic check skipping the hooks — then on the half of the second that was left, a scout stream dropped mid-answer marking a budgeted session's accounting incomplete and killing it on the next admission; all fixed; the third approved by both). The note is `docs/releases/v0.37.0.md`.

- **The scout .** The plan and audit hats send one question at a time to a read-only scout, a fresh model with the four read tools and no shell, reading under the asking hat's gate; only its answer comes back, with the paths and lines it rests on, and the chat row says what it read and what it cost. Not a hat: nothing on the rail, nothing to switch to, so the 1.0 gate's "no new specialist hat" holds. `[scout]` names a connection and model (a cheap one) and caps one question. The scout's spend is the asking hat's but marked as the scout's, so the context ring, a resumed session's size, the last reader and the status strip keep to the hat's own calls; a failure of the scout's request is its result and the turn goes on, except a stream dropped mid-answer under a budget, which ends the turn on that call as the hat's own would (PR #101 rounds 1 and 2). From the outside gap analysis of 0.36.0 and the user's call of 2026-10-21. `DECISIONS.md` 2026-10-22.
- **The check after edits .** `check` in `.ryter/run.toml` is the project's fast check (`cargo check`, `tsc --noEmit`, `pyright`, `go vet`); in the build hat Ryter runs it itself after each round that edited files and gives the model the errors, capped, as a message before its next round, with a `check` row in the chat; it runs through the `run_project` hooks like the model's own call, and its row is answered on every ending, Esc included (PR #101 round 1). Chosen over an LSP client: the same saving (the model sees the compiler's errors without a paid round) with nothing to install and no server running project code under the looking hats. Owed: a live measurement of check rounds avoided. `DECISIONS.md` 2026-10-22.
- **A first run starts on the key you exported .** From the outside gap analysis of 0.36.0: the quick start with only `OPENROUTER_API_KEY` failed on the keyless built-in default; now a keyed connection wins over one without, the All hats model stays on its own connection, and the web guard's test no longer depends on the machine's DNS. `DECISIONS.md` 2026-10-21. From the same report: the GitHub description no longer sells the crew removed on 2026-10-01, and the README screenshots show the one-rail screen (staged offline, `docs/screenshots/HOW.md`).
- Open: no seat in `/models` for the scout (config only); the scout's answer is in the event log, not the chat; `max_usd` is checked before a round, so one question can overshoot by its last round; the first keyed connection is the config's alphabetical order, not the file's; a failing check after the turn's last round waits for the next turn; the live measurement of check rounds avoided; the 0.36.0 items.

### 0.36.0 — All hats lists every connection (2026-10-21)

Released 2026-10-21 (PR #100, six rounds: one review approved every round, the other rejected five times on the list leaking across connections and the worker's stale copies — the session's row matched by id alone, the book kept from the old cache, a dropped model's price left on the header, the worker's startup copy of the connections, the merged route save, the tables-first header, a removed connection's late list, the old `spacexai` name on the view, the first frame priced from the tables, a fetch's answer landing in the wrong slot; all fixed; the sixth approved by both). The note is `docs/releases/v0.36.0.md`.

- **All hats lists every connection**, on the user's call of 2026-10-21: the *All hats* seat in `/models` has the same list as a hat's, every keyed connection's models, each row naming its connection, and a row from another connection moves the session there with its key, prices, route, model check and live connection (`model · id · using connection`). `/model <id>` by hand stays on the current connection. `DECISIONS.md` 2026-10-21.
- **Each connection's rows are its own.** A list refreshes its connection's rows alone, one id on two connections keeps the session's own price and window, the price book and the header are built from the same book (the connection's list first, the tables behind it) at the first frame, on Enter and as a list lands, the saved route records the header as shown (an unpriced model included), "loading" lasts until every keyed connection has answered or failed, and a connection added or removed in `/provider` reaches the worker at once: a removed connection's late answer is nobody's, one fetch per connection, each with a generation.
- Open: the generation logic in the worker loop is covered by the offline drives, not a unit test; `last.toml` holds the canonical name for a session saved under `spacexai`; the seats column shows the model, not the connection; the 0.35.0 and 0.34.0 items.

### 0.35.0 — one answer for every question (2026-10-21)

Released 2026-10-21 (PR #99, three rounds: the first rejected on the trust card's leftover cursor, four questions the pass had missed and a held Enter answering a destruction card when the guard ended; the second on the `/sessions` delete line losing its sentence at 80 columns; all fixed; the third approved by both). The note is `docs/releases/v0.35.0.md`.

- **Every question takes the same keys**, on the user's call: `Enter` is yes, `Shift+Enter` is yes for the session on the allow card where that answer exists, `n` is no; `y` and `a` still work unsaid. Sixteen questions had five schemes. The allow card, the cards asked every time, the plan and audit cards, `/new`, the trust card, save-or-discard in `/settings` and `/budget`, the removes in `/rules`, `/permissions`, `/hooks`, `/skills`, `/mcp` and `/provider`, `x` in `/changes` and `d` in `/sessions`. No typed id, name or word anywhere. `DECISIONS.md` 2026-10-21.
- **A held key is not a press.** The half-second guard stays, and an Enter less than 200 ms after the previous one on a card is the same key still down (autorepeat without key-release reports) and answers nothing, on the allow card and the plan panel.
- Open: `Shift+Enter` is its own key only under the kitty keyboard protocol, elsewhere it allows once; Ctrl+Enter and Alt+Enter on a card answer allow once (a reviewer's note, left); `d` in `/skills` on a built-in or project-overlay skill asks, then the core refuses; the 0.34.0 items (the `/sessions` panel's columns and `$0.00`, the README screenshots, the light theme's slab, the card not dissolving on closing).

### 0.34.0 — the views go (2026-10-21)

Released 2026-10-21 (PR #98, three rounds: the first rejected on the welcome's sessions count read once at startup, the second on my fix running before the view knew the project, both fixed; the third approved). The note is `docs/releases/v0.34.0.md`.

- **No views.** The Hats page, the Sessions page, the three tabs on the top bar and `Alt+1`–`Alt+3` are gone on the user's call: the Hats page was read only and said what the rail says, the Sessions page only resumed where `/sessions` does everything. The top bar is the brand alone. `DECISIONS.md` 2026-10-21, `docs/sidebar-design.md` §19.
- **The rail is a readout.** `F6`/`F7`, the cursor on the hats and `Enter` to wear one are gone; a click on a hat row still wears it, `Tab` and `Shift+Tab` reach every hat from the prompt. The hint bar's right end is empty while the rail is up, `hat · spend` when it is folded.
- **The welcome names `/sessions`** only when the project has an earlier session with something in it; the count is read from disk at startup, on `/new` and a resume, and after a delete, and a test follows the real startup path.
- Open: the `/sessions` panel did not take the page's columns (hat, messages, spend, updated) and prints `$0.00` for an unpriced session where the rail says `$?.??`; below 100 columns the four hats at once are only in `/models`; the README screenshots still show the tabbed screen; the light theme's slab untried by a person; a card does not dissolve on closing.

### 0.33.0 — one rail, the softer screen, round ends, motion (2026-10-20)

Released 2026-10-20 (PR #97, two rounds: the first rejected on six real defects in the new behaviour, all fixed in 1f4ba2a). The note is `docs/releases/v0.33.0.md`.

- **One rail at the right**, 28 columns at 100 and 44 from 132, with the hats at its top (the worn hat over three rows, the others on one), the turns, the context ring, the spend rows, the changes and the plan; the left rail and the three-pane tier gone; the conversation at the left edge. No Activity block: a running turn turns a square on its status row beside the shimmer.
- **Softer lines**: dotted hairlines, slab cards with no shadow (the line box kept in sixteen colours and mono), `╰─` closing the turn, capped line gauges, round Powerline ends on the chip and the tab (`[ui] caps` = auto | round | square, the terminal asked once at startup), no tint behind the worn hat.
- **Motion after the frame** with tachyonfx: a card fades in from the hat colour, a hat switch sweeps the chip, the welcome gathers. Ratatui 0.30 and crossterm 0.29 came first. Drawn on the design canvas and built step by step on the user's choices.
- **Open, from the reviews:** the README screenshots still show the two-rail screen; the light theme's slab is untried by a person; a card does not dissolve as it closes; below 100 columns there is no rail and no popout for it; the hint keys looked boxed in the user's terminal though the bytes carry the right background.

### 0.32.0 — cache reads and writes priced for every model (2026-10-20)

Released 2026-10-20 (PR #96, two rounds). The note is `docs/releases/v0.32.0.md`.

- **The cached rate is never lost.** The first Anthropic run on 0.31.0 billed every cached token at the input rate: the model list (input and output only) had been laid over the shipped row and its cached rate. A list now fills what the book does not know and never undoes a cache discount; the tables carry each provider's cache write (five quarters of input at Anthropic and OpenAI) and were read against the price pages on 2026-10-19; OpenRouter's list brings its cache rates; SpaceXSI's own cost (`cost_in_usd_ticks`) and OpenAI's cache-write count are read; writes are in the ledger, `ryter spend`, the spend panel and its CSV.
- **A pulled price catalog.** For a model nobody ships, the public models.dev catalog is pulled once a day into `~/.ryter/prices.json`; the shipped tables win for a model they know (the review's round 1 found the order reversed), and `[spend] catalog = false` stops the pull and leaves the file unread.
- **The doctor reads a saved key from the home it was given,** so its test no longer depends on the machine's `~/.ryter/keys`.
- **Open from it.** A live turn on each wire against the provider's console; the sidebar's three price fields are drawn nowhere since 0.30.0 and want removing; a pulled Grok row goes long one token later than the shipped one.

### 0.31.0 — Anthropic and OpenAI built in, SpaceXAI renamed SpaceXSI (2026-10-19)

Released 2026-10-19 (PR #95). The note is `docs/releases/v0.31.0.md`.

- **Four built-in connections.** `anthropic` (Messages API) and `openai` (Responses API) sit beside `spacexsi` and `openrouter` as equals in `/provider`, `doctor`, `ryter connections` and `--connection`; a key in the environment or saved on the row makes one live. `openai_compat` stays the kind for any other chat-completions server and no longer presumes a model.
- **SpaceXAI is SpaceXSI.** The kind, the built-in and the docs follow the company's name; `spacexai` still loads as `spacexsi` everywhere a file says it, and a key saved under the old name is found.
- **Claude 4.6 and later think.** Adaptive thinking at the chosen effort instead of a token budget, which those models reject; OpenAI gets the reasoning effort like OpenRouter. Claude and GPT models are priced and have their windows in the gauge.
- **Open from it.** A live turn on the real Anthropic and OpenAI APIs was not made before the release; the user's first Anthropic run showed the cached-token pricing fault fixed next (above).

### 0.30.0 — the workspace is the only screen, and the polish before a review (2026-10-19)

Released 2026-10-19 (PR #94). The note is `docs/releases/v0.30.0.md`.

- **One screen.** The ledger and classic layouts, the `^t` workbench and `[ui] layout` are removed on the user's call (2026-10-19). `/changes` is the changes panel everywhere; a settings file that still names a layout loads. Clicking the status row opens the reasoning pane again, and a `NO_COLOR` screen draws no drop shadow.
- **Polish before a content creator's review.** A panel sits on a cleared band and the hat chip stays readable under it; a cost is never a fake `$0.00`; the hint bar carries the open card's keys; the workspace reads in the light theme and in sixteen colours; a short Hats page names every hat; the README's screenshots are the workspace.

### 0.29.0 — model check, G4–G7 leftovers, hats rename, permissions MVP (2026-10-15)

Released 2026-10-15 (PRs #85–#92). The note is `docs/releases/v0.29.0.md`.

- **Model check on choose.** `/models` probes a hat's model when it is picked. PR #85.
- **G4 project blast.** Scoped `tmux` kills; nested repos under scratch protected. PR #86.
- **G6 cost truth.** Context gauge uses `input_tokens`; round-cap and budget share one stop voice. PR #87.
- **G5 curl headers.** Secret-looking headers/`-u`/etc. ask like bodies. PR #88.
- **Hats rename.** `[model]` / `[hats.*]`; `Role::{Plan,Build,Audit,Scribe}`. PR #89.
- **G7 streamed bash.** Live tool-row output via `ToolLive`. PR #90.
- **`/permissions` MVP.** Panel browse/add-rule; card `r`. PR #91.
- **Anthropic thinking + tools.** Thinking blocks echoed on Messages tool rounds. PR #92.

### 0.28.0 — workspace B+E, ask-friction G1–G3, and two 1.0 gates closed (2026-10-14)

Released 2026-10-14 (PRs #79–#83). The note is `docs/releases/v0.28.0.md`.

- **Workspace B+E.** Project cost on the Spend instrument; quieter top bar (brand dots stay). PR #79.
- **G1–G3 ask friction.** Own-turn/`rm` and scratch copies (#80); looking-hat toolchain probes and safe `sed`/`awk` (#81); permission wait timeout is not a user denial (#82). rustls 0.23.46 for deny CI.
- **1.0 item 1 closed; item 3 Linux closed.** User call 2026-10-14 from fiscus and tunes; macOS and model-on-choose stay open. PR #83.

### 0.27.0 — the workspace is the screen Ryter opens on (2026-10-14)

Released 2026-10-14 (PR #78). The note is `docs/releases/v0.27.0.md`.

- **The workspace layout is the default.** Conversation, Hats, and Sessions are tabs on the top bar (`Alt+1`/`Alt+2`/`Alt+3`). The hat rack is the sidebar, and instruments sit on the right. `Tab` moves inside the current mode and `Shift+Tab` switches mode. `/` is the only palette key. Ledger and classic stay in `/settings`.

### 0.26.0 — three panes on a wide screen, and a hat switch during a turn is the next message's (2026-10-11)

Released 2026-10-11 (PR #74, three review rounds: the prompt's width between three panes, the wheel over the rail, then the spend drawer the first finding had also named). The note is `docs/releases/v0.26.0.md`.

- **Three panes on a wide screen, and a hat switch during a turn is the next message's (0.26.0).** From 150 columns the hats are back at the left on a rail, the conversation centred, the measurements at the right, both columns growing 30 to 40; the one sidebar stays between 100 and 149. A `Tab` while a hat works chooses the hat for the next message only, and the screen draws the hat working (spinner, `now`, the reply's name) apart from the hat on (the chip, `▸`). Both from the user's run of 0.25.1 on a wide terminal with a model per hat (`DECISIONS.md` 2026-10-11). Still owed from 0.25.0: the README screenshot and a look at the light theme.

### 0.25.1 — the column at the left, the sidebar grows with the screen, Shift+Tab is the direct switch again (2026-10-10)

Released 2026-10-10 (PR #73, both reviews approved first round). The note is `docs/releases/v0.25.1.md`.

- **After the user's first run on 0.25.0 (0.25.1).** The conversation's column sits at the left and the sidebar grows from 30 to 40 columns with the screen, so a wide terminal no longer has a blank left margin where the rack was; `Shift+Tab` is the direct switch again both ways and the specialists picker is gone, by the user's choice even for three or four specialists. `DECISIONS.md` 2026-10-10 (third entry), `docs/sidebar-design.md` §17. The note is `docs/releases/v0.25.1.md`.

### 0.25.0 — the sidebar screen, and a specialist's prompt opens on its request (2026-10-09 to 2026-10-10)

Released 2026-10-10 (PR #72, three review rounds). The note is `docs/releases/v0.25.0.md`. Owed from it: the light theme on the new screen (the README's screenshots were retaken on 2026-10-18).

- **0.25.0 — the sidebar screen.** The first developers to use Ryter said it works well and looks like a toy. After a first pass on the old layout (below), the layout chosen by the user over five rounds of mockups and written as `docs/sidebar-design.md`: one permanent sidebar where every row is a measurement, an event or a name (the hats as a ledger with turns, spend and verdict; what the model is doing now; context; spend with its cap; the files touched; one permissions row), no top bar, `RYTER` in capitals at the top of the sidebar, no fedora anywhere, plan blue, build green, one colour for every specialist, a muted palette, an opening screen in place of the welcome line, and the specialists picker on `⇧tab`. Driven against the simulated provider at 120×40, 80×24 and in sixteen colours; the build notes are the contract's §17. Open: the light theme on this screen, the README's screenshot, and whether `⇧tab` should switch directly while there are only two specialists. The same developers asked for more specialists; that is a separate conversation, and no specialist hat is added before 1.0.

- **0.25.0 — the screen reads as a tool, not a toy.** After a few people who saw it said so: the fedora watermark is off unless asked for, the hat that is on is the one colored thing, the transcript's rows are led by space rather than dots and keep a turn's time and cost on its closing line, the prompt asks its question without repeating the hint bar, the rack is headed `HATS` and shows no rows of zeros, and the pulse card is there only while a turn runs. The README's screenshots are from before this pass and are owed new ones. `DECISIONS.md` 2026-10-10, `docs/hat-rack-design.md` §18.

- **0.25.0 — a specialist's prompt opens on its request, and an audit asked for in the hat asks first.** Choosing the audit hat puts "Audit this project" in the prompt and choosing the scribe puts "Document this project"; `Enter` sends it. In the audit hat that, or any message beginning "audit", shows the card with the model and a cost range before anything is spent; a no spends nothing. Anything else said in the hat runs with the range said in the chat first. The range is now what audits have really taken (6 to 30 requests, the cache counted, each request priced on its own), and what an audit cost is kept however it was asked for. From the terminal-app run of 2026-10-09, where two audits cost $2.05 after "about $0.10" and "about $0.17" had been said. Open from it: a declined audit's turn closes as "✓ answered"; whether `/audit` should stay now that the hat asks.

### 0.19.0 to 0.24.1 — the gate after a real run, package checks, web search, root by `sudo`, and selecting with the mouse (2026-10-04 to 2026-10-08)

Released. The notes are under `docs/releases/`.

- **0.24.1 — a model chosen for "All hats" is every hat's.** In `/models` (and with `/model <id>`) it puts each hat that had its own model back to following, and says which. Reported by the user from their own use. `DECISIONS.md` 2026-10-08.

- **0.24.0 — text is selected with the mouse.** Hold the left button and drag to highlight; letting go copies to the clipboard (OSC 52 and the desktop's tool). In the conversation the selection is the text: it stays on it through scrolling and streaming, scrolls when held past the pane's edge, and copies a code block without its frame. `Alt` selects a rectangle. `DECISIONS.md` 2026-10-07, `design.md` R-SEL-01 to 06, guide "Selecting text". The release PR's reviews found four ways the highlight and the copy disagreed (the workbench's pane, what is drawn over the conversation, a dim line of code taken for the frame, a drag from a card) and one more in the second round; all fixed before the merge.

- **0.24.0 — four small things.** An audit's verdict of pass is refused over a finding that failed (the tunes run's audit read PASS above "1 of 5 failed"). `list_dir` and `glob` say when there is nothing to list. `/rename`, `/budget` and `/settings` open their fields on what they hold. A question's card gives the model's latest words as its reason, not what it said a response or two earlier (the card could open before the screen had caught up).

- **0.23.0 — the build hat may ask to run a command as root.** `sudo <command>` asks on a card of its own (`y` only, every time, yolo included) and sudo's question for the password is answered in a panel in Ryter; the password goes to sudo alone. Every refusal holds as root, and only the plain spelling is read. From the tunes run of 2026-10-07. `DECISIONS.md` 2026-10-07, guide "As root". The release PR's reviews found four more ways a root command could print what the account can't read (a listable folder, an interpreter under another name, a link made earlier on the line, an unreadable pipe); all four are closed, and a root command now runs in a call of its own.

- **0.22.0 — the search provider has a row in `/provider`.** Under the connections: Enter chooses Tavily, SearXNG or off; Tavily goes straight to the key prompt, SearXNG asks for the server's address; `k` on the row re-enters the key. The choice is saved to `settings.toml` (`search_provider`, `search_url`), which wins over `config.toml`'s `[search]`. Asked for by the user on 2026-10-06: the panel showed only model connections, and nobody should have to remember `/provider set-key tavily`.

- **0.21.0 — web search through a provider of the user's.** `[search] provider = "tavily"` (a key, stored as `tavily` like a connection's) or `"searxng"` (a server of the user's, Docker or elsewhere); the DuckDuckGo scrape is gone; `[features] web` is on by default; `web_search` and `web_fetch` are the plan and audit hats' tools, as `check_package` is, and the build and scribe hats are refused them and told who uses them. Chosen by the user on 2026-10-05: Tavily for its free tier, SearXNG so nobody is made to take a key.

- **0.21.0 — `check_package`.** The plan and audit hats ask a dependency's registry (crates.io, npm, PyPI, the Go module proxy) for its latest release and OSV.dev for the advisories against the version in use, in one call, with no key and no `[features] web`. The user's placing on 2026-10-05: plan and audit yes, build and scribe no. Serves the plan hat's research and the audit's findings; web search through a provider is the entry above.

- **0.20.0 — the fiscus-run patch.** The user's first real run on 0.19.0 (2026-10-04/05): an expense tracker (Fastify, Vite, Postgres) through plan, build, audit (fail 5/7, repair, fail 1/7, repair, pass), scribe, then dark mode through the same, for $2.67; every hat did its job and the repair loop closed. Its 156 shell commands replayed through the gate asked 24 times and were refused 5; two patches take it to 4 and 2, and three of the 4 are probe deletions a live session credits to the turn that made them, leaving `git push`. What changed, two of them by the user's decision: deleting a file of the turn's own (in scratch space, or made this turn) does not ask; naming a secret in a pattern or to `git check-ignore` is not reading it; what `curl` sends as text (a `-d` body, a `-F` field, a header) names no file; a `#` comment is not a command and an apostrophe in one opens no quote; `git remote -v`/`show`/`get-url` are looks; the audit's `write` refusal says what the audit may do; `events.jsonl` has an `asked` line per card, and `at`/`turn` on tool calls. Left alone: a key-named file written to `/tmp` (the secret rule), and the two empty sessions (13 ms, 29 s) the run left, unexplained.

- **0.19.0 — the driving-run patch.** Claude drove two real projects (a FastAPI service, a terminal to-do app) through plan, build, audit and scribe with real models on 2026-10-04 for $0.94; the flow held (1.0 item 1, first pass; the user's own run is still owed). The five things it showed: the run-file card takes the inset slot instead of floating over the chat; the plan and scribe hats may look at the product (`curl` GET/HEAD to its own address, a project program's `--help`/`--version`) and the refusal says what they may run; `export NAME=value` sets a variable as `NAME=value` does, so the same deletion gets the same card; the allow card's title names the segment that asked; an audit that used the product says its own data was not restored. Left alone by decision: a defect the audit model files as a pass (the model's call; the card stays pass/fail) and the cost card's cross-project history.

- **0.19.0 — the polish patch after 0.18.0.** Queued by the user and the 0.18.0 reviews: the audit card on a failure offers Enter alone (`y` goes); the guide's stop message names `--rounds` beside `/settings` and `[limits] rounds`; the allow card's own key row at 100×30 fits only `⏎` while the foot line shows all three; an audit filed with no verdict repairs on Enter, where the contract defines only pass and fail; the classic layout's foot line does not take the warn color while a card is open.

### 0.13.0 to 0.18.0 — the hat rack, the lenient gate, three hats, two rows, the screen (2026-10-02 to 2026-10-04)

Released in six releases over three days, each from a dev → main PR with two external reviews; the notes are under `docs/releases/`.

- **0.18.0 — after the first session on 0.17.0.** One spinner: the activity strip is gone from the solo and classic screens, and the reasoning pane opens in the conversation under the status row (`^r`, or a click on the row), under the turn's closing line after. The rounds one message may use are `[limits] rounds` (150; `0` lifts the cap), *rounds a turn* in `/settings`, `--rounds N`. The scribe, asked for documentation, writes `README.md` and `docs/guide.md`. A passed audit's card closes on Enter; a failed one repairs in build on Enter as on `y`.

- **0.17.0 — a busy model is unmistakable.** From the first real session on 0.16.0: a model thought for minutes with nothing on screen but a dim strip, the reasoning pane read empty, the pulse sat at zero, then nineteen writes landed at once. The strip was drawn into the composer's rows on the rack screen and painted over (a one-index slip in `draw_solo`, which also drew the scrollbar into the strip's rows). Now: the conversation ends on a live status row (`thinking · 1:40 · 12k tokens`, `running <tool>`, `waiting for the model` after three quiet seconds, `waiting for you`), the strip's ticker follows the tail of what the model last said or thought, the pane says `nothing streamed yet` while that is so, the pulse says `waiting` when busy with nothing arriving, the hat's chip on the bar spins, and the event drain paints between tool results so a batch of writes arrives as rows. The simulated provider can stream at a pace (an iterable response), which is how this was tried in a terminal. The allow card followed: inset in the conversation's column, the chat laid out above it rather than painted over, capped at a third and scrolling inside, announced in the status row and a warn-colored foot line, with an optional bell (`[ui] bell`, off).

- **0.16.0 — two rows on the hat rack.** `docs/specialists-design.md`, built in four patches on 2026-10-03: plan and build above the line, audit and scribe below; `Tab` within a row, `Shift+Tab` between rows; the review hat is the audit hat, runs everything behind a checkpoint that puts the tree back, files its findings with `file_audit` to `.ryter/audit.md` and a dated copy, and ends on a card whose `y` hands the audit to the build hat; the offer of an audit after a build is gone; `.ryter/plan.md` is written beside the dated plan and picked up by a session with no plan on record; the scribe hat writes documentation only, on its own model seat. The one hat change Ryter makes itself is plan into build when the plan is written. Open: a scout hat (read-only, cheap, for questions) when the need shows; the builder delegating to a specialist is a decision of its own.

- **0.15.0 — three hats: the test hat is removed.** Plan, build and review. The tester's own conversation, the test offer, `/test`, the scenario report and the receipt's "tested" mark are gone; `run_project` and `propose_run` are the build and review hats' (the plan hat starts nothing). Old sessions that name the test hat load and open in build. The gate loses the tester's write guard, the part that needed a rewrite rule per program. DECISIONS entry of 2026-10-03. Open: review as the second pair of eyes still cannot drive a window or a terminal app.

- **0.15.0 — the test hat's dead ends, from the first real session on 0.14.0.** A wrapper in front of a program named by a path (`timeout 60 .venv/bin/python x.py`) was refused in the build and test hats: the program's own word was read as a file, and the link under `.venv` points at a system place. A `stop` of `pkill -f name` ended its own shell, read as a failed cleanup, and every `start` after it was refused until `/stop` passed, which it never could; it counts as a stop that worked now, a proposed run file is told to write `[n]ame`, and a corrected `stop` is the one the retry uses. The refusal hint no longer claims a write when the gate refused for another reason. The test hat itself went the same day (the entry above); `run_project` holds the product for the build and review hats, and a product with no address is taken to be up once its start command settles.

- **0.14.0 — the gate runs the work and asks for what no checkpoint undoes.** In the build and test hats, edits, toolchains, scripts anywhere, inline code, system programs, unknown commands, the project's containers and ordinary git run without a prompt; deleting, discarding work in git, publishing, leaving the machine, writing outside the project, scratch space and home, and the project's `.env` ask. `[permissions]` (`edit`, `bash` patterns) moves any ask either way and never opens a refusal. `/yolo`, `/tools yolo`, `--yolo`: every question is yes, refusals hold. Fixed on the way: here-document bodies were judged as commands; `$PWD`, `$(pwd)`, `$HOME` and `cd ~` were unreadable; `cd -` after a `cd` in the same command; process substitution and shell functions; `docker inspect` and `compose config` as looks that print the project's variables. Replaying the two real sessions: 130 tool calls meet 10 prompts, 39 meet 3. DECISIONS entry of 2026-10-02. Residual closed later: `/permissions` TUI panel + card `r` add-rule (see ask-friction G3 follow-up).

- **0.14.0 — the wander, and three refusals that were reads.** Commands start without `OLDPWD`; a compose or `docker run` after a `cd` out of the project asks; the review hat may `GET` the project's own address and list the stash; the build hat may `cp .env.example .env` with a `y`; a refusal for a secret path says what it is about. The fewer-prompts question this left open was decided the same day (the entry above).

- **0.14.0 — tweaks from the first real session on the hat rack screen.** The prompt is the conversation column's width, with the side columns running to the foot. Checks are three rows, `success` / `warning` / `failure`, with the same words in the build and test blocks; the tests row is gone from the instruments; a `PULSE` card shows tokens a second with eight seconds of history. The build hat may write the project's `.env` with a `y` each time, and the test hat uses a compose stack the build hat already brought up. `/yolo` followed, with the gate change above.

- **0.13.0 — the hat rack screen.** The solo screen is redesigned to `docs/hat-rack-design.md`: a bar naming the four hats, a hat rack on the left (each hat's model, turns, spend and its own figures), instruments on the right (model, context, session and project spend, guard, uncommitted changes), one accent color set by the hat, and a fedora watermark in that color behind the conversation. Side columns fold away on narrow screens and `^b` opens them as a panel. A new session starts in the plan hat; `[ui] start_hat` and `/settings` choose build, review or the last hat used, and `ryter --hat` overrides for a run. Headless runs still default to build. Left open: whether to keep the classic layout, and a person's look at the light theme with the watermark.

- **Live acceptance evidence:** ten-task OpenRouter run (`docs/acceptance-2026-10-02.md`, removed 2026-11-26, in git history), $0.418755831 of $5: six hidden-test passes, five complete passing hat flows, three false review passes and three false Test passes. Keep external review and improve requirement coverage before treating model verdicts as completion evidence.

- **0.12.0 — fixes from the release's external reviews.** Parallel tool calls a provider sends under one index with their own IDs stay separate calls. A project's `.docker/` folder is its work again; only `.docker/config.json` is protected at any depth. The commit panel's commit, and reverts made before a provider is connected, run inside the sandbox scope, so Git hooks do. Under a budget, every unpriced model is stopped after one call, not only the last one seen.

- **0.12.0 — review repair 8a: acceptance and benchmark.** A full simulated session covers plan approval, build, review, approved Test commands, resume, undo/redo, later user edits and commit receipts. Isolated CLI checks cover routing, all four hats, interrupted accounting, budgets and recovery. The ten-task benchmark now validates references, measures hidden acceptance and false passes, and distinguishes simulated accounting from opt-in live charges. Explicit CLI routes override saved hat defaults for that run.

- **0.12.0 — review repair 7c: session sandbox scopes.** Each tool, hook, automatic Git operation and approved lifecycle command runs in a fresh scope with only the active session’s notes and pages. Other sessions and private records stay closed. Session switching keeps working without accumulating grants.

- **0.12.0 — review repair 1 follow-up: protected path components.** Shared secret classification now catches credential directories at the project root as well as nested paths. All four hats reject direct reads, shell reads and linked aliases; grep skips their contents. Example environment files and published verification keys remain readable.

- **0.12.0 — review repair 8d: Git scratch ownership.** Each checkpoint, initial-index probe and commit message owns a unique private scratch directory in Git metadata. Cleanup runs on success and failure. Concurrent snapshots preserve the real index; concurrent session appends remain readable after resume.

- **0.12.0 — review repair 8c: MCP transcript and public guidance.** Inbound transcript reads return bounded active-conversation snapshots without taking the agent lock. CLI socket examples supply a path, and current documentation describes four hats and the actual command/sandbox permissions.

- **0.12.0 — review repair 8b: installation and dependency checks.** Bootstrap installation verifies signed checksums with the updater’s pinned key and uses unique atomic staging. Tampered/missing signatures, changed archives and linked executables preserve the existing install. CI checks dependency advisories, declared licenses and registries; release archives carry dependency notices. Removed unused YAML/plist loaders and replaced the yanked yoke-derive version. Two transitive maintenance notices (bincode and paste) remain explicitly tracked pending upstream/UI migrations.

- **0.12.0 — review repair 7b: bounded output.** Shell pipes retain fixed head/tail buffers while draining continuously. File paging and grep stream bounded lines; oversized/skipped lines and capped search results are explicit. Edit/diff inputs and directory/note enumeration have finite limits too.

- **0.12.0 — review repair 7a: context limits.** Admission and the gauge follow the active hat’s route, include tool schemas and reserve output space. Configured or cached model limits override the fallback. Compaction retains user constraints and assistant notes, can shorten older tool results within one turn, and must reduce size. Oversized turns and commit drafts stop before calling the provider.

- **0.12.0 — review repair 6b: session recovery.** Resume recovers torn final records in either conversation and the spend ledger, keeps an original backup, and reports the recovery. Complete/middle corruption fails without changing the logs. Spending reconciles from the ledger without lowering older cached totals; uncertain recovery keeps the budget closed.

- **0.12.0 — review repair 6a: MCP responsiveness.** Blocking requests use bounded workers while cancellation stays available; overlapping prompts receive a busy response. CLI status and spend use completed-turn snapshots, and a disconnected prompt owner cancels its active work.

- **0.12.0 — review repair 5: project lifecycle.** Run commands preserve quoted spaces and newlines. Every failed start cleans up its owned process group and approved stop command; failed cleanup stays recorded and retryable, including after resume. Readiness requires successful HTTP over HTTP or HTTPS, and an occupied address is not claimed by a new start.

- **0.12.0 — review repair 4: streamed tool identity.** Chat and Messages retain per-call indices; Responses retains item identity separately from its result call ID. Interleaved calls reconstruct and execute their own arguments on all three protocols.

- **0.12.0 — review repair 2b: undo from nested directories.** Snapshot differences retain repository-relative paths and stay within the launch directory. Undo and redo restore those paths from the repository root, preserving unrelated files, the branch and the user’s staging area.
- **0.12.0 — review repair 2a: socket paths.** Binding an MCP socket preserves every existing path, including stale sockets. An occupied name produces an actionable error instead of deleting data.
- **0.12.0 — review repair 3: spending integrity.** Commit drafting obeys the same budget admission checks as turns. Interrupted calls retain reported usage and mark accounting incomplete; a budget then stops further requests even after resume. Missing override rates remain unknown.

- **0.12.0 — review repair 1: file-read boundaries.** Project instructions, prompt overrides and memory refuse linked files and directories; memory has one 48 KB cap. Search refuses linked files, and nested `.env` variants follow the same secret rules as root files. Regression tests cover all four hats. Remaining repair stages are in `docs/review-2026-10-02.md`.

- **0.11.0 — the gate judges what runs, not what was written.** From the release's first round of external reviews. The gate expands patterns and lists as the shell does and judges every match; follows `cd`; reads option values, unspaced redirects and the shell's own words; refuses what changes how the shell reads (`HOME=…`, `shopt`, `env -C`); reads inline-code flags per interpreter; judges `git`, searches through folders and container paths. The plan and review hats no longer write the user's folder. Ryter's own files are never written or read through a link, and its records are kept from outside the sandbox.
- **0.11.0 — fixes from two independent reviews, before the acceptance run.** One agent read the permission gate and one the Test hat and run file, neither having written them. Twenty defects, each fixed with a test: secrets printed by commands the gate didn't count as printing, `xargs` and `/dev/stdin` as ways round, the review hat running scripts it had just written, `docker cp` and mounts of the folder above the project; the run-file panel cutting long commands, approval recorded for a file other than the one shown, headless self-approval, a review reading the tester's conversation, a start left half up, a product started twice, the receipt in a project that is a subfolder of its repository, and the screen and the agent disagreeing about the hat. Also: the trust question is not asked for Ryter's own files, and each conversation has its own context gauge.
- **0.11.0 — `/tmp` is open under the sandbox profiles.** `workspace` and `read-only` grant `/tmp` and `/var/tmp` to read and write, and no longer point `TMPDIR` at Ryter's own folder. The home folder stays shut under a profile. `mktemp` in scratch space runs unasked in every hat.
- **0.11.0 — a test's report comes back, `/test`, and the offer.** The tester files its report with `report_test`: each scenario pass, fail or not reached, a failure with what was expected, what happened and how to see it. It is saved under `.ryter/tests/`, given to the shared conversation as one message when the tester's turn ends, shown there as a card, and carried on the commit receipt ("test ✓ kimi-k3"). `/test` asks for a test; one is offered after a review that passes; a failed test offers its fixes in the build hat, and the fixes are offered a review. Ryter's own files in the project (plans, decisions, the run file, reports) no longer count as changes to review or make a review out of date.
- **0.11.0 — the run file, and stopping what a test started.** `.ryter/run.toml` holds a project's start command, ready address, test commands and stop command. The tester proposes it (`propose_run`), the user approves it on a panel, and Ryter runs what was approved itself (`run_project`: start, test, stop, status), keeping a foreground start command up. Approval is of the file's content and is kept in Ryter's home, so a file that arrives with a clone or is changed later is asked about again. The product is left running: `/stop` stops it, quitting asks, and a later session is told it is still up.
- **0.11.0 — the Test hat, with a conversation of its own.** A fourth hat on `Tab`, which now goes round in the order the work does (plan → build → review → test), and a fourth seat in `/models`. It works in its own thread, saved as `test.jsonl` beside the shared one and resumed with the session; the chat shows the tester's thread in the test hat and the shared conversation in any other, and a running turn's output goes to the conversation it is part of whichever is on screen. It runs what the build hat runs without asking, plus `curl` to the project's own address, and it can't edit, delete or move the project's files. The model can't switch into or out of it in the middle of a turn. Not yet: the report into the main conversation, `/test` and the offer, the run file, and stopping what a test started.
- **0.11.0 — less asking.** In the build hat, toolchains (any subcommand), the project's own programs, programs installed under the home folder, the project's containers (`docker`/`podman` build, compose up/down/run/exec, `docker run` with the project's folders) and `cd` inside the project run without a prompt. Still asking: edits, system programs that change files by hand, deletion, publishing and sign-in, tools for a service elsewhere, and in Docker removing volumes, stopping a container by name, another machine, and handing a container the host. Scratch space (`/tmp`) and the home folder are open to every hat to read and write, except credentials, startup files, another repository, and deletion. The model is told to use Docker when both it and Podman are installed, and what a sandbox profile shuts. The sandbox itself is unchanged: `workspace` still shuts `/tmp` and the home folder.
- **0.11.0 — decisions are recorded against the plan.** An approved plan is not edited. Where the work differs from it (the user said to, or a step couldn't be done as written), the model records what the plan said, what is built instead and why with `record_decision`; Ryter writes the entry to `.ryter/decisions.md` under that plan and the chat says "decision recorded: …". The review's brief points at the plan's entries, so a decided difference is not reported as a defect. Only the plan and build hats may record one, and only against a plan approved in the session.
- **0.11.0 — crew mode is removed.** Ryter is one mode: one model in the project, in the plan, build or review hat, each hat on its own model if the user wants.
  - Gone: the lead, architect, builders and auditors; the task queue, worktrees and patches; the crew board, the crew builder, `/crew`, `/crews`, `/solo`, `/agents`, `/auditor`; the per-task cap and step limits; `ryter crew …`; and `ryter bench` with its published results. About 20,000 lines.
  - Kept working: configuration and sessions written for crew mode still load (a crew session opens in the build hat), and a project's total still shows what crew mode spent there.
  - `ryter serve` and `ryter mcp serve` run a message in the build hat, where they used to hand it to the lead.
  - The ten benchmark tasks stay in `bench/` for a benchmark on the hats; nothing runs them today.
- **0.11.0 — a reviewer tests in the project's containers.** The review hat may run a test or lint command with `docker compose run` or `exec`, and look at what is running. `docker build` works under a sandbox profile. Before this a reviewer on a Docker project reported that the machine had no Docker.
- **0.11.0 — one reviewer.** The review hat takes the audit's place: `/audit` and the offer after a build turn run a review in that hat, on its model, against the approved plan. The commit receipt says whether the work was reviewed. The 0.10.0 audit model and limit carry over.
- **0.11.0 — a model for each hat.** `/models` lists *All hats*, *Plan*, *Build* and *Review*; a hat follows *All hats* until it has its own. The hats share one conversation, and the chat says what re-reading it costs when another model takes over.
- **0.11.0 — no panel is drawn off the screen.** `/models` crashed the program beside the rail on a terminal under about 158 columns wide (since 0.9.1). Panels are sized to the space they are drawn in.
- **0.11.0 — a plan is approved in its own panel.** The model shows a plan with `present_plan`; the user approves (it is saved under `.ryter/plans/` and built in the same turn), says what to change, or rejects it.
- **0.11.0 — a `/rules` panel.** Two tabs, the rules for every project and for this one: read them, add a rule, remove a line, open the file in an editor. No model call; `/rules <text>` still asks the model to save one.
- **0.11.0 — sandbox profiles explained, and `workspace` made usable.** `/settings` compares `off`, `workspace` and `read-only` under the field. Under a profile, commands can write `/dev/null`, read and run toolchains under the home folder, write their download caches, make temporary files (in `/tmp`, see the entry above), and move a file from one folder to another. Keys read from the environment stay out of every command.
- **0.11.0 — the updater waits for a file that is still being written.** Its version check of a downloaded release failed now and then with "Text file busy", when another thread started a process at that moment. It waits that out.
- **0.10.0 — the benchmark.** The suite is nine tasks: a feature across four Python modules, bugs in two modules that only show together, a Rust crate, a TypeScript library, and one piece of work split into three builder tasks, two side by side. A task says what it `needs` and is skipped where that's missing. `ryter bench --publish docs/bench` writes the page and the data, compares the run with the last one published, and exits 1 on fewer accepted or more false passes; cost is shown and never fails it. The published run is replaced only by one as good, and a run that measured nothing (no task ran, or no model answered) fails.
- **0.10.0 — your rules for every project.** `~/.ryter/RYTER.md` goes into every role's instructions, ahead of the project's `RYTER.md`. The model changes it with `update_rules` (taught by the built-in `rules` skill, also `/rules`), and only after the user has seen the change and said yes: the prompt holds the whole change and takes `y` once its end has been on screen, `--always-approve` doesn't skip it, a headless run saves nothing, and the sandbox keeps the file read-only.
- **0.10.0 — the shell tests are race-free.** `a_detached_process_holding_the_pipe_does_not_hang` raced `setsid` against the group kill under CI load. Its job now leaves the group with `set -m` and writes its pid before the command goes on. Both background tests find and stop their process by that pid (`rustix`), not `pkill -f`, `pgrep -f` or `setsid`.
- **0.9.1 (`0.9.1-patch`) — the crew is chosen in one visit to `/models`.** Two panes: the seats (lead or solo, architect, builder, auditor) with their models, and the chosen seat's models. Enter sets the model and goes back to the seats on the next one, rather than closing. The panel chrome gained `input_indent` (the search row beside a left column) and `keys_in_body` (per-pane key hints). Also the first release that 0.9.0 can update to.
- **0.9.0 (`0.9.0-patch`) — Ryter updates itself.**
  - At launch, at most once a day, Ryter installs a newer signed release in the background and says to restart. `[update] mode`: install, notify, or off.
  - `ryter update [--check]` does the same on demand.
  - Releases are signed: the workflow signs `SHA256SUMS` with the `RYTER_SIGNING_KEY` secret, and Ryter checks the signature against `release/ryter-release.pub.pem` before it installs. Only release-workflow builds replace themselves.
- **0.8.2 (`0.8.2-patch`) — an MCP server's last words.** `LiveServer::gone` waits up to 500 ms for the stderr reader to reach its end (`stderr_done`) and for the child to be reaped, so the exit reason reaches the error. Found by a flaky CI run of `a_server_that_exits_says_so` on 0.8.1.
- **0.8.1 (`0.8.1-patch`) — a folder of projects stays as it is.**
  - `git::holds_repos` finds repositories in a folder's folders, or one level down, when the folder isn't a repository with commits. It skips only folders the folder's own ignore rules leave out, in git's order of precedence (with the first `.gitignore` when Ryter will write it). `ensure_repo` refuses a first commit there, and git checks again at any depth by staging into a private copy of the index. A crew turn stops before its first model call. Solo mode edits without `/undo` there.
  - The rail and the `$` drawer name the folder the project cost is counted in when it isn't the one Ryter runs in (`View::project_root`).
  - A failed turn's error reaches the screen before the turn closes, so it reads `✕ failed`.
  - From the 0.8.0 review: headless pages say headless, and `load_skill` refuses hidden files.
- **0.8.0 (`0.8.0-patch`) — skills the model loads, and pages.**
  - Skills are listed in the solo and lead prompts (name and description), and `load_skill` reads one. `model-invocable: false` keeps one to the palette.
  - A built-in `canvas` skill, and a `show_page` tool that saves a page to `~/.ryter/pages/<session>/`, sealed from the network, and opens it (`[ui] open_pages`).
  - Covers part of the 1.0 item "the model has the tools the job needs". Next on it: images end to end, a terminal-app viewer, and a browser.
- **0.7.1 (`fix/0.7.1`) — caps that ask, retries that resume, rejections counted.**
  - At its dollar cap a task asks the user (`crew::raise_cap`: +$5, +$2, or stop) and carries on in place when raised. `Meter` keeps raised caps per task, and `Task.cap_usd` keeps them across runs.
  - A task still at its cap asks, or stops, before spending anything.
  - A stop after the build is committed sets `Task.gate_next` with the handback, and the next run skips the builder.
  - Rejections are counted in all per task (`Meta.rejections`), shown on the lane card, and at every third the user is told to choose a stronger builder. Ryter names no model and switches nothing.
  - `/models` has a tab per seat (lead or solo, architect, builder, auditor; `←→`), and `/crew` only switches the mode. The ready-made and saved crews are `/crews`.
  - Found in a $9.22 run: five rejections, a cap stop, and the lead recreating the task and rebuilding it.
- **0.7.0 (`feat/0.7.0`) — live lanes and the rail.** Chosen from eight designs on the canvas: C1 for crew, S2 for solo.
  - **Engine:** specialists send `SubagentLive` while they stream: waiting, thinking, writing, or running, with the output's last three lines. Reports are throttled to 200 ms, and a change of phase is sent at once. `bash` passes its newest output through `ToolContext.live`.
  - **Board:** a card per worker with a chip, a meter and the output tail; a PULSE tile; spend in the last minute; `^r` hides reasoning. Cards shrink to fit.
  - **Solo:** a rail with the name, the session, the hat as a colour block, the model and context, spend by turn, and the last turn's files. The prompt is boxed in the hat's colour. `^b` and `[ui] panel` drive it.
  - Found when a crew run sat still for ten minutes while its architect thought, and the solo screen had no name and the costs at the bottom.
- **0.6.5 (`fix/0.6.5`) — only models the account can use.** OpenRouter's models come from `/models/user`, which applies the account's privacy settings, provider rules, and guardrails, with tools filtered client-side. The full tool list is the fallback.
  - Before a crew run, `Agent::refused_seats` asks each connection's `Provider::refused` about the seats it will call: in the catalog but not on the account's list. A refused seat pauses the crew before anyone is paid.
  - An auditor whose provider fails is `SignOff::Unreachable`, and the task keeps its branch. Any non-cancel failure after the builder committed keeps it too.
  - A paused crew is drained once a turn.
  - Found when a run paid $4.43 for design and build, then the auditor (claude-fable-5.1) was refused under zero data retention and the branch was deleted.
- **0.6.4 (`fix/0.6.4`) — the model picker opens at once.** OpenRouter's models are listed with `?supported_parameters=tools` (0.16 s, while the full catalog stalled for minutes).
  - Each connection's last model list is kept (`llm::model_cache`), and the picker opens on it while a fresh one downloads on a thread of its own, with a client of its own.
  - After 30 s the picker says the provider is slow; the download goes on for up to 5 minutes and fills the cache.
  - Turns no longer wait behind a model list.
  - Found when OpenRouter's `/models` took 75 s and more to trickle in; Reeve looked instant because it kept its last list.
- **0.6.3 (`fix/0.6.3`) — mission control as designed.** The crew screen is design D's layout:
  - tiles for SPEND, TASKS, CHECKS, ELAPSED;
  - the plan on the left at full height, with a legend at its foot;
  - on the right, the lanes, each with its task's cost, and the LEAD box holding the conversation and the prompt;
  - the strip names the seats' models and the patch.

  `tab` picks a lane and `⏎` opens its transcript. The bar says `esc stop the crew`. A blocked task's reason is the audit's first finding, not its `[model · review]` header. Left out of the mockup on purpose: lane progress bars (there is no real measure of progress) and `p plan`.
- **0.6.2 (`fix/0.6.2`) — the plan is drawn.** Mission control's plan is boxes in their state's color, left to right by what waits on what, joined by `──┬─▶` / `└─▶`, as the design showed. A blocked task's full reason, and a task's other prerequisites, are listed under the drawing. A plan too big for the space falls back to the tree, and a long plan keeps its top rows with `… N more rows` instead of losing them.
- **0.6.1 (`fix/0.6.1`) — the views are in sight.** A strip across the top of the ledger names the views, `chat`, `changes ^t`, `crew board` (`/crew` in solo mode), and lights the one on screen. In crew mode the board shows before there's a plan, and the workbench replaces it rather than sitting under it. `^t` is in the bar's keys. In 0.6.0 the workbench was behind an unadvertised key, and a crew session that started with a question showed no board, so it looked like there was one view.
- **0.6.0 (`feat/0.6.0`) — the ledger layout.** The default screen is one reading column on a timeline:
  - questions `●`, model text `◆`, tool steps `├─` led by dots to what came of them, and a measured closing line `└─` per turn;
  - finished turns fold to one line (`^o` opens them);
  - a borderless prompt, and one bottom bar with the mode, project, model, context, and turn, session, and project cost against the budget;
  - `$` opens a spend drawer.

  `[ui] layout = "classic"` keeps the 0.5 screen, switchable in `/settings`.

  **Mission control** in crew mode: spend, tasks, patch, and time tiles; the plan as a tree drawn from `AgentEvent::Tasks` queue snapshots; one lane per worker. Specialist activity is kept in `activity.jsonl`.

  **The workbench** (`^T`, `/changes` on the ledger): changes, commands, and turns beside the chat and a diff inspector, with per-change undo (`review::revert_hunk`, recorded for `/undo`), file undo, and turn undo.

  All three designs (A, B, D) are from the design canvas.
- **0.5.7 (`fix/0.5.7`) — crew builds in order.** Tasks take `after` (ids that must land first); in a project with no build manifest, the task that creates it runs first and alone. Tasks waiting on a blocked one never start, and the lead is told what they wait on once, not after every reply. A builder's `STATUS: BLOCKED` skips checks, audit, and retries and carries its fix to the lead. Auditors may answer `VERDICT: UNVERIFIED` when the code can't be built yet; such work lands on the patch marked, and the patch needs checks to land. With no checks set, Ryter detects them from the manifest and asks once. From a real run that spent $2.29, mostly on retries against a scaffold that never landed.
- **0.5.6 (`fix/0.5.6`) — outbound MCP that doesn't hang.** Each server's stdout is read on its own thread; a call waits with a deadline (`timeout_secs`, default 120s; 60s to start) and stops on Esc, sending `notifications/cancelled`. Replies are matched by id: notifications, log lines, and late replies are skipped, and server requests are answered (`ping`) or refused. The hub is locked only to route a call, so one slow server doesn't stall the rest. `isError` results are errors; an exited server is named with its last stderr line. `search_tool` matches every word and lists each tool's arguments. `@modelcontextprotocol/server-everything` failed to connect before (a notification arrived ahead of the `initialize` reply). Inbound MCP is still to review.
- **0.5.5 (`fix/0.5.5`) — spend counts what you pay.** Anthropic prompts are counted whole: cache reads and cache writes (1.25× input, never counted before) are priced at their own rates, and OpenRouter's cache rates are read from its catalog. With a session budget set, a model with no price is not called again after its first unpriced call, in solo, lead, and crew; the reply that came back is kept. A crew task's caps count what it spent on earlier runs (`Task.spent`).
- **0.5.4 (`fix/0.5.4`) — model lists show only models that can chat.** `:batch` routes and image or audio models are left out of `/models`, the `/audit` chooser, and `ryter models`, read from the catalog's output types (id patterns where a catalog gives none); router models such as `openrouter/auto` stay.
- **0.5.3 (`fix/0.5.3`) — approving like Reeve, clearer menus.** The approval card docks above the composer (what, why, risk, change); `⏎` allows after a 500 ms guard, `a` allows one named kind of action for the session, `n` denies, destructive commands take only `y`. Panel keys on the panel's last row in color; search inside the model picker and help; the picker opens on the current model. Fixed: the picker's `$-1000000/M` footer for routers, `/provider` showing a connection's default model instead of the one in use, and form keys in the hint bar during a prompt. The look (palette) is still to decide: options on the comparison page, Copper proposed.

- **0.5.2 (`fix/0.5.2`) — `/undo` puts back what the turn changed, and only that.** The user's own edits since stay; `/undo` refuses over them unless forced; `/redo` reverses an undo; gitignored files the model writes are saved first.

- **0.5.1 (`fix/0.5.1`) — `/audit`, offered after changes.** `/second` is now `/audit` (kept as an alias), and Ryter offers an audit when a build turn changes files: `y` audit, `n` pass, `s` stop offering.

- **0.5.0 (`feat/0.5.0`, notes in `docs/releases/v0.5.0.md`) — `/second`, a second opinion in solo** (2026-09-27; DECISIONS entry of that date). The user chooses the reviewer from the live catalog, with each model priced for the review, and a dollar limit per review. Every review asks first, and the limit is kept before each step. Tried live: grok-4.7 caught both planted bugs in a `median` (a string sort, and the even-length case) for $0.02 of a $1.00 limit, and "fix those" fixed them with tests. Crew work is frozen except for bugs until a solo-versus-crew benchmark says it earns its setup.
- **0.4.0 (`feat/0.4.0`, notes in `docs/releases/v0.4.0.md`) — turns that end, and edits you can see** (2026-09-26; see the two DECISIONS entries of that date). Fixed, each with a test that failed first:
  - a waiting patch looped the lead to the round cap on every message;
  - keep-alives held a stuck stream open for good;
  - the stream waited for socket EOF after `[DONE]`;
  - errors sent mid-stream became empty "completed" replies;
  - characters split across chunks were corrupted;
  - Anthropic input tokens were dropped from spend;
  - Esc mid-command left the session unusable, and nothing repaired it;
  - the same failing call ran to the round cap;
  - the round cap stopped silently;
  - prompts ignored Esc and `^c`;
  - `git commit` without `-m` waited on vi;
  - `search_replace` misses gave no location, and CRLF files never matched;
  - an interrupted task stayed `running` for good;
  - the permission prompt cut a `propose_edit` to 160 characters.

  New: inline diffs in the chat, `^o`, and diff previews on edit prompts.
- **0.4.0 — the shell gate reads a command the way the shell will** (2026-09-26; DECISIONS entry of that date). Closed, each with a test:
  - the never-run list was bypassed through wrappers (`env -i sudo`, `timeout 5 sudo`, `nice dd`, `xargs ssh`), escapes (`s\udo`), computed names (`$(echo sudo) ls`, `$X`), `eval`, `find -exec`, `fd -x`, `busybox`, and `git -c alias.x=!…`;
  - the review hat ran `cargo fmt`, `npm install`, `npx <pkg>`, `make install`, and `node -e`;
  - read-only tools ran programs (`sort --compress-program`, `rg --pre`, `git grep -O`) or wrote (`yq -i`, `git diff --output`);
  - bare `env` was read-only.
- **Security, still open:** the never-run list doesn't bind a builder that writes a script (Landlock is the boundary, and it's off by default); shell reads can reach `.env` indirectly (`grep -r`, `xargs cat`); environment secrets other than Ryter's keys are visible to commands; no independent adversarial pass of the new gate yet.
- **Audit findings still open** (verified 2026-09-26, not yet fixed):
  - **Spend:** the lead and solo hats have no token cap (with a budget set, an unpriced model is now stopped instead; see 0.5.5).
  - **Headless:** `ryter -p` exits 0 on `MaxTurns`, `Truncated`, and `Stuck`, and `TurnFinished` carries no stop reason.
  - **Streams:**
    - Tool-call fragments are keyed by id, not `index`, so interleaved parallel calls merge.
    - A stream dropped mid-reply loses the partial text.
    - A `Retry-After` wait is followed by the backoff wait as well.
  - **Crew (from the 2026-09-28 run):**
    - Builders ran `sudo` and wrote into `~/.local` with the sandbox off; the prompt now forbids it, but nothing enforces it.
    - A builder's scratch folder inside its worktree (`.scratch/`, `.probe/`) is committed with the task.
    - Worktree paths are shown whole, which reads as work outside the project.
  - **Chat:** the user's own message is rendered as markdown, so `everything__echo` shows as "everythingecho" (found 2026-09-27).
  - **Shell:** programs that read `/dev/tty` (ssh or gpg prompts) wait out the command timeout.
  - **Compaction:** it can't shrink a single long turn, because it keeps at least four user turns.

- 0.2.0 TUI redesign (`design.md`) — all seven phases landed on `0.2.0-patch`; PR to `dev` for outside review, then `dev` → `main`
- `gaps.md` review closed: G-01..G-07 all fixed. One new item opened there — S-01, the snapshot harness cannot see style, so `R-POP-04` (dim behind a panel) is unassertable
- Resolve `design.md` open items in review: O-01 drop `Spend` as the `busy` fallback once headless/MCP consumers read `TurnFinished`; O-02 `ryter doctor --json` (CLI, not the panel); O-03 `light` theme shipped but marked experimental; O-04 per-message copy deferred with the clipboard question (mitigated: `Ctrl+G` releases the mouse so terminal selection works)

### 0.2.0-patch — solo mode: one model, three hats (2026-09-21)

- Starts in build; `Tab` cycles build / plan / review; `/crew` enters crew mode (crew builder first), `/solo` leaves
- Per-hat permission rules in the user's tree; `/undo` checkpoints before each build turn; git set up for non-repositories (never in the home folder)
- Mode badge on the message box, mode in the header, crew cards only in crew mode, wider right-hand panel; `ryter --hat`
- Fixed on the way: `python3 -m …` and `python3 --version` were refused as inline code for every role; `2>/dev/null` was refused as a write outside the workspace

### 0.2.0-patch — the lead routes the crew; live-tested (2026-09-21)

- One conversation with the lead; phases, `/plan` `/build` `/handoff`, `--mode`, and the MCP phase tool removed. Tasks carry a role; the architect's tasks build in the same pass; `hold` for design-only
- Five paid live runs on a real crew (Opus architect, grok-4.6 builder, glm-5.3 auditor, deepseek lead), about $4.3 in total. Run 3: a precise two-module request; the lead wrote the tasks, two builders ran in parallel, both were audited, one patch commit, 25 tests, $0.15 in 2 minutes. Runs 4–5: a request that needed a design; the architect split it into three tasks, the $1.40 cap stopped the third, and `ryter -c -p continue` finished it; one 12-file commit, 76 tests, a working CLI, $1.72, of which $0.91 was the architect
- Fixed from those runs: tool errors ending tasks, cut-off replies lost, empty architect results counted as done, audit probes and `.pyc` files committed, builders serialized on blocking tools, crew reports overwritten, auditors re-running checks, inline-code refusals that gave no way round, the lead not knowing the date, a budget stop that said only "budget exceeded" and left the lead unaware on the next message, no way to continue a session headless, an architect that wrote its design three times
- Specialists report activity to the chat as they work

### 0.2.0-patch — local models, tiered crews, benchmark (2026-09-21)

- `local` connections (Ollama / LM Studio / llama.cpp): keyless, $0, fail fast when down; Anthropic endpoint fixed; first socket-level provider test
- `ryter crew suggest [--apply]` and `s` in `/crew`: cheap builder, independent strong auditor, strong architect, fenced against price-only traps found on a live catalog
- `ryter bench`: real crew, fresh repos, hidden acceptance tests, false passes, cost per accepted task; starter suite with a soundness test
- Crew spend written to disk as charged, so an interrupted run still has a record

### 0.2.0-patch — cost, patch, independent sign-off (2026-09-21)

- Crew metered: every specialist round priced, attributed, logged, and counted against the budget; per-task USD and token caps
- Scoped specialist context (~10k → ~1–2k tokens/round for builders on this repo); stable per-turn system prompt; rolling cache breakpoint on Anthropic routes; retry in place; per-role limits
- Patch as the unit: tasks land on an integration branch; the user's branch gets one commit when every task is done and the combined checks pass
- Auditors must differ from lead and builder; auditor panel with focus/paths, first FAIL stops
- `propose_edit` fast path, approved by a person
- `docs/cost.md` cost model

### 0.2.0-patch — crew rebuilt around sign-off (2026-09-21)

- Streamed tool calls reassemble on every backend; Anthropic models can call tools (they could not); Messages specialists receive their role prompt
- Build pipeline: integrate into the worktree, harness-run checks, auditor `VERDICT: PASS`, serialized `--no-ff` land; nothing lands with the auditor off; conflicts never touch the user's checkout and are re-audited
- Tasks carry `brief` + `files`; disjoint scopes run in parallel; the architect writes the real queue
- Planner folded into architect; phases plan → build → audit, old names still parse
- Serial memory writers; builder handback contract; crew report returned to the orchestrator
- All four prompts rewritten with output contracts pinned by tests; `grep` gains `path` / `include`
- `crew.md` design contract; `docs/product-direction.md`

### 0.2.0-patch — review fixes (2026-09-21)

- Tool calling on the Responses and Messages backends: `tool_calls` / `tool_call_id` were dropped on the request side, so every agentic turn past the first shipped an empty assistant message and an invalid `role: "tool"`. Broken out of the box, since the default connection is spacexai/responses. Per-backend body tests added.
- Permission gate rewritten to judge shell commands per segment; 13 table-driven tests where there were none.
- Safety coherence: `Enter` no longer allows on the permission modal, the auditor no longer bypasses the gate, auto-merge refuses a dirty checkout and lands `--no-ff` with a recorded undo sha.
- Provider reliability: retry with backoff and `Retry-After` on transient failures; idle-read timeout instead of a total request deadline.
- Cost control: every tool result capped at 32k keeping both ends, `read_file` pages with `offset`/`limit`, prompt caching on the Messages backend, truncation surfaced as `StopReason::Truncated`.
- Shell usable for real builds: `-c` instead of `-lc`, 120s default with a per-call `timeout_secs`.
- Secrets: a key lives in one store (keyring xor 0600 file, reported to the user), the SSRF guard resolves DNS and unwraps IPv4-mapped IPv6, the Landlock writable set no longer includes `keys/`.
- TUI: panels own the body (G-01/G-02/G-06), unknown spend renders `?%` not `$0.00` (G-04), empty cards absent (G-03), hint bar keeps cancel/quit (G-05), session card leads with title+phase (G-07), `Ctrl+G` releases the mouse for text selection.

### 0.2.0 — TUI redesign (2026-09-20)

- Phase 1 Foundation: `Message` model, unicode-aware wrapping, LRU render cache, `ChatScroll` with stick-to-bottom + auto-release, sticky turn header, scrollbar
- Phase 2 Reading: speaker headers (`[ui] username` → git → `$USER` → `you`), markdown block+inline renderer, syntect + two-face highlighting on Ryter’s palette, extended theme with light/dark/16-color/`NO_COLOR` degradation
- Phase 3 Writing: multiline composer with bracketed paste, prompt history, secret mode, single `KEYMAP` table, context-aware hint bar
- Phase 4 Awareness: activity strip (collapsed ticker / `Ctrl+R` pane), `TurnStarted`/`TurnFinished` core events with duration and breakdown, card-based info panel with drop order
- Phase 5 Command surface: `CommandSpec` registry, fuzzy command palette with categories and keybinding column, `PanelStack` framework, shared chrome, form widget kit
- Phase 6 Panels: every slash command is a bordered panel (`/settings` `/provider` `/models` `/crew` `/mcp` `/skills` `/hooks` `/sessions` `/agents` `/spend` `/theme` `/tools` `/auditor` `/phase`), new `/context` `/help` `/doctor`; permission / ask / trust are modal interrupts; inline ask bar removed
- Phase 7 Polish: `[ui]` config section, golden snapshot suite at 80×24 / 100×30 / 120×40 / 160×50, redraw budget test, `RYTER.md` chrome rule replaced, decisions recorded

### 0.1.x

- Rust workspace, BYOK SpaceXAI + OpenRouter, spend `$?.??`
- Session, agent loop, TUI, worktrees + auditor auto-merge
- MCP inbound/outbound, skills, hooks, themes
- Compact, doctor, Landlock opt-in
- Last-used provider/model, catalog price/window on load
- Project memory: ROADMAP + DECISIONS + notes
- Planner and architect spawn from the queue; tagged specialist chat; short handback
- Per-role `[specialists.*]` routing; queue batches run in parallel up to `max`
- `/crew` assigns models per role; factory default follows the orchestrator
- Real cancel (Esc / `/cancel` / `ryter_cancel`) kills bash process groups
- `ryter serve --socket` / `--bind` + token; TUI attaches on `~/.ryter/ryter.sock`
- Session `/resume` `/rename` `/delete`; `ryter sessions` / `ryter resume`
- `/agents` roster; Enter kills one specialist
- `/mcp` floating inbound/outbound menu, bearer tokens, client links
- `/skills` and `/hooks` floating menus (list, add stub / add hook, remove)
- TUI permission Ask (`y`/`n`/`a`) and `ask_user`
- `/spend` table overlay; `/settings` (budget, warn, max, sandbox, inbound, web)
- `ryter connections` list/add/remove/test; `ryter models`
- First-run writes `~/.ryter/config.toml`; TUI “trust this project?”
- Extra builder turn on merge conflict; `~/.ryter/logs/ryter.log`
- `[features] web` + `web_fetch` / `web_search` (SSRF-blocked)

## Blocked

- (none)
