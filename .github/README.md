<!-- Made from README.md by .github/readme.py: edit README.md, then run python3 .github/readme.py. -->

> **Ryter lives on [codevault.sh/zypher-systems/Ryter](https://codevault.sh/zypher-systems/Ryter).** This is a mirror; the code, releases and issues are there.

# Ryter

Ryter is Zypher Systems’ terminal AI coding harness.

One model works in your project, with you, and `Tab` switches between its two working modes, **plan** and **build**; `Shift+Tab` reaches the specialists, **audit** and **scribe**. Each mode can run on a model of its own: a strong one to plan, a cheaper one to build, a different one to audit, a small one to write the docs. Bring your own keys: **SpaceXSI**, **OpenRouter**, **Anthropic** and **OpenAI** are built in, and local model servers (Ollama, LM Studio, llama.cpp) work without one.

![Ryter in build mode: the conversation holds the request, the diff of app/server.js and the new test file, and the reply with its cost; the rail at the right has the four modes with their models and spend, the plan on record, the context ring, the spend per mode and the two uncommitted files.](https://codevault.sh/zypher-systems/Ryter/raw/HEAD/docs/screenshots/build.png)

Linux first. The current release is 0.44.3. Apache-2.0.

## Install

```sh
curl -fsSL https://codevault.sh/zypher-systems/Ryter/raw/main/install.sh | sh
```

This installs a prebuilt binary to `~/.local/bin` for Linux on x86_64 (static, any distro), from Ryter's releases on codevault. The download is checked against the release's `SHA256SUMS` first. `RYTER_VERSION=v0.44.3` pins a release and `RYTER_INSTALL_DIR` picks the folder. Releases up to 0.44.3 also have arm64 Linux and macOS (Apple Silicon and Intel) builds; newer ones build from source there (below). Linux gets the full feature set; on macOS everything works except the Landlock sandbox and the bench, which are Linux-only. On Windows, run Ryter under WSL2: the installer sees Linux there and installs the Linux binary. There is no native Windows build; the command gate reads POSIX shell commands and paths, and a port is not planned before 1.0.

The installer verifies signed checksums against the same pinned release key as the updater. It requires OpenSSL 3+ with Ed25519 support; set `RYTER_INSTALL_OPENSSL` to its executable if it is not the default `openssl`. Unsigned older releases and invalid signatures are refused before extraction.

Ryter keeps itself up to date. When it starts, at most once a day, it checks for a newer release. If there is one, it installs it, and you restart to use it. `ryter update` does the same on demand, and `ryter update --check` only says whether one is out. An update installs only when its signature matches Ryter's release key and the download matches its checksum. `/settings` → *updates* changes this to *notify* (say it's out, don't install) or *off*. Releases before 0.9.0 don't update themselves: run the install script once more to get 0.9.0.

From source (Rust 1.88+): `cargo install --git https://codevault.sh/zypher-systems/Ryter ryter-cli`. A build from source doesn't update itself; update it the way you built it.

## Quick start

```sh
export OPENROUTER_API_KEY=...   # or XAI_API_KEY, ANTHROPIC_API_KEY, OPENAI_API_KEY, or a local model: see below
cd your-project
ryter doctor                    # checks keys, terminal, sandbox; no network
ryter                           # the TUI, in plan mode ([ui] start_mode picks another)
ryter -p "say hi"               # one headless turn
```

Copy `config.example.toml` to `~/.ryter/config.toml`. If you put `api_key` in that file, `chmod 600` it.

Your standing rules for every project go in `~/.ryter/RYTER.md`, and a project's own go in `RYTER.md` at its top. Ryter gives both to the model on every message. Tell it "from now on…" or type `/rules`, and it offers to save the rule: you see the change and say yes before anything is written.

Full usage: [docs/guide.md](https://codevault.sh/zypher-systems/Ryter/blob/docs/guide.md).

## How it works

One model works in your files. `Tab` cycles its mode, and the message box shows the mode in its own color:

| Mode | Does |
| --- | --- |
| **plan** | reads and proposes; shows you a plan to approve, adjust or reject; changes nothing |
| **build** | changes your files; your toolchains and the project's containers run, and edits, deletions and publishing ask first |
| **audit** | runs everything the project has against the plan you approved, the product included, and files its findings on a card you can hand to the builder; a checkpoint puts back what it changed, and what you edited meanwhile is kept |
| **scribe** | writes the documentation and nothing else: `.md`, `.txt` and their kind; give it a cheap model |

![Ryter in plan mode. Plan is the filled chip on the prompt and the marked mode on the rail, read only on its own model; the conversation still holds the diff from the build.](https://codevault.sh/zypher-systems/Ryter/raw/HEAD/docs/screenshots/plan.png)

- **A plan is approved in its own panel.** `y` saves it as `.ryter/plan.md` (and a dated copy under `.ryter/plans/`) and the build starts from that file; that is the one mode change Ryter makes on its own. Where the work later differs from it, the difference and the reason are recorded in `.ryter/decisions.md`, which an audit reads.
- **Each mode can have its own model** (`/models`). The modes share one conversation, and Ryter says what it costs when a different model takes over.
- **An audit is a mode and `Enter`.** `Shift+Tab` puts the audit mode on with "Audit this project" in the prompt, `Enter` asks, and a card says what it will cost before it starts (`/audit` asks for one from any mode). It ends on a card: the verdict and the findings, written to `.ryter/audit.md`; `Enter` again hands them to build mode to repair.
- **Before each build turn Ryter checkpoints your files**, and `/undo` puts them back. `/changes` shows what changed, file by file with diffs, and can undo a single file.
- **`/commit`** drafts the message from the diff and from what the model said about why, and commits the files you choose. Its receipt trailer records the model, the cost, the test result and the review (`Ryter: deepseek-pro-latest · $0.34 · tests ✓ 13 passed · review ✓ grok-4.7`).
- **Every call is priced** as it happens, for the session and for the project: cache reads and cache writes at their own rates, and where the provider states what it charged (SpaceXSI, OpenRouter), that figure. A model with no known price shows `$?.??`, never a fake `$0.00`. `/budget 5` sets a budget for the session: when spend reaches it, Ryter asks before it goes on (a headless run stops there). The `/budget` panel holds the budget every session starts with, a limit for one message, and a budget for the project's month.
- **Web search** is a row under the connections in `/provider`: Tavily, your own SearXNG server, or off. The choice is saved, and the session you are in starts using it at once.

Nothing is committed unless you commit it.

## Tasks solved per dollar

The bench's ten tasks, given to Ryter, Claude Code and OpenCode on the same model, `claude-opus-5-5`, each in a fresh copy of the same project with the same brief, scored by hidden tests. All three solved all ten; the difference is the cost.

| Tool | Solved | Cost | Per solved task |
|---|---|---|---|
| Ryter | 10/10 | $0.73 | $0.07 |
| OpenCode | 10/10 | $1.17 | $0.12 |
| Claude Code | 10/10 | $2.42 † | $0.24 |

† Claude Code's own estimate at list prices; it was signed in with a subscription, so nothing was billed per token. The other two are what Anthropic charged an API key. A second pass the next day gave the same ten solved each and totals within three percent.

The same ten on `mistralai/mistral-large-4-0` through OpenRouter, every cost what OpenRouter charged:

| Tool | Solved | Cost | Per solved task |
|---|---|---|---|
| Ryter | 9/10 | $0.30 | $0.03 |
| Kilo | 9/10 | $0.41 | $0.05 |
| OpenCode | 9/10 | $0.52 | $0.06 |

All three failed the same task the same way, which is the model's doing. The runs, how they were made and what they do not show are in [`docs/bench/`](https://codevault.sh/zypher-systems/Ryter/blob/docs/bench/README.md); `bench/compare.py` makes another with the tools you have installed.

Run it yourself on Linux: `/benchmark` in the TUI, or `ryter bench --level hard --budget 5` from a shell, runs the same tasks on your model and key and writes the table under `~/.ryter/bench/`; `bench/compare.py` in this repository runs them through the other tools too.

## CLI

```
ryter                         TUI
ryter -p TEXT [--json]        one headless turn
ryter -c -p TEXT              continue the latest session headless
ryter --mode build|plan|audit|scribe -p TEXT    (default build)
ryter --mode build             the TUI in that mode, for this run
ryter --connection spacexsi|openrouter|anthropic|openai
ryter --sandbox off|workspace|read-only
ryter spend [session]
ryter spend --project         this repository, across sessions
ryter connections [add|remove|test|set-key]   (bare: list)
ryter models [connection]
ryter sessions
ryter resume [id]
ryter mcp serve               inbound MCP on stdio
ryter serve --socket /tmp/ryter.sock  inbound MCP on a unix socket
ryter serve --bind HOST:PORT --token …
ryter doctor
ryter update [--check]        install a newer signed release, or only say if one is out
ryter trust                   trust this dir’s .ryter/
ryter --version               no config, keyring, or network
```

Budget exceeded exits `3`. Unknown model prices display as `$?.??`, never a fake `$0.00`.

## License

Apache-2.0. See `LICENSE`.
