<!-- Made from README.md by codevault for the GitHub mirror: edit README.md, and codevault offers the change. -->

> **Ryter lives on [codevault.sh/zypher-systems/Ryter](https://codevault.sh/zypher-systems/Ryter).** This is a mirror; the code, releases and issues are there.

# Ryter

Ryter is Zypher Systems’ AI coding harness, in your terminal and in a desktop window.

One model works in your project, with you. It starts in **auto**, planning and building on its own, and `Tab` switches it to **plan** or **build** when you want to steer. Each mode can run on a model of its own: a strong one to plan, a cheaper one to build. Bring your own keys: **SpaceXSI**, **OpenRouter**, **Anthropic** and **OpenAI** are built in, and local model servers (Ollama, LM Studio, llama.cpp) work without one.

![The TUI after a turn in auto: the request, the diff of app/server.js and the new test file, and the build model's reply. The prompt reads Auto · Build. The rail at the right has the modes with their models, the plan auto took, the context gauge, the three uncommitted files and the todo list, every step done.](https://codevault.sh/zypher-systems/Ryter/raw/HEAD/docs/screenshots/auto.png)

**The window**, `ryter-gui`, is the same Ryter on the desktop: the same sessions, modes, gate and settings, read from the same `~/.ryter`, so you can start a session in one and carry on in the other. The installer puts both in place, with Ryter in your applications menu. The guide's [The window](https://codevault.sh/zypher-systems/Ryter/blob/HEAD/docs/guide.md#the-window) has the details.

![The window after the same turn: the project's sessions on the left; in the conversation, the plan model's read and plan, the plan taken in auto, the build model's todo list, edits and reply; on the right, the modes, the context gauge, the todo list and the three changed files; the message box with Plan, Build and Auto and the model chip.](https://codevault.sh/zypher-systems/Ryter/raw/HEAD/docs/screenshots/window.png)

Linux first. The current release is 0.66.0. Apache-2.0.

## Install

```sh
curl -fsSL https://codevault.sh/zypher-systems/Ryter/raw/main/install.sh | sh
```

This installs both programs to `~/.local/bin` for Linux on x86_64, from Ryter's releases on codevault: `ryter`, the TUI (static, any distro), and `ryter-gui`, the window, with its entry in your applications menu. The window needs glibc 2.35+ (Debian 12, Ubuntu 22.04, Fedora, Arch, openSUSE, or newer) and WebKitGTK 4.1; most desktops have it, and the installer names the package when yours doesn't. `RYTER_GUI=0` installs the TUI alone, as it does on a machine with no desktop session (a server, ssh) unless you set `RYTER_GUI=1`. Already have Ryter from before 0.61.0? Run the install script once more to add the window, or, once your Ryter is 0.62.0 or newer, run `ryter update` (or `/update`) on a Linux desktop to add it; from then on both update together. The download is checked against the release's `SHA256SUMS` first. `RYTER_VERSION=v0.44.3` pins a release and `RYTER_INSTALL_DIR` picks the folder. Releases up to 0.44.3 also have arm64 Linux and macOS (Apple Silicon and Intel) builds; newer ones build from source there (below). Linux gets the full feature set; on macOS everything works except the Landlock sandbox and the bench, which are Linux-only. On Windows, run Ryter under WSL2: the installer sees Linux there and installs the Linux binary. There is no native Windows build; the command gate reads POSIX shell commands and paths, and a port is not planned before 1.0.

The installer verifies signed checksums against the same pinned release key as the updater. It requires OpenSSL 3+ with Ed25519 support; set `RYTER_INSTALL_OPENSSL` to its executable if it is not the default `openssl`. Unsigned older releases and invalid signatures are refused before extraction.

Ryter keeps itself up to date, both programs together. When either starts, at most once a day, it checks for a newer release. If there is one, it installs it, and you restart to use it. `ryter update` does the same on demand (so do `/update` in the TUI and *Update now* in the window's settings), and `ryter update --check` only says whether one is out. On a Linux desktop, `ryter update` and `/update` also add the window if it isn't there yet, once they have checked that it runs; the update at launch only says, once, that they can. `/settings` → *updates* → *add the window* (or `RYTER_GUI=0` at install) turns that off. An update installs only when its signature matches Ryter's release key and the download matches its checksum. `/settings` → *updates* changes this to *notify* (say it's out, don't install) or *off*. Releases before 0.9.0 don't update themselves: run the install script once more to get 0.9.0.

From source (Rust 1.88+): `cargo install --git https://codevault.sh/zypher-systems/Ryter ryter-cli`. A build from source doesn't update itself; update it the way you built it.

## Quick start

```sh
export OPENROUTER_API_KEY=...   # or XAI_API_KEY, ANTHROPIC_API_KEY, OPENAI_API_KEY, or a local model: see below
cd your-project
ryter doctor                    # checks keys, terminal, sandbox; no network
ryter                           # the TUI, in auto mode (Tab for plan or build; [ui] start_in picks the start)
ryter-gui .                     # the window, in this project
ryter -p "say hi"               # one headless turn
```

Copy `config.example.toml` to `~/.ryter/config.toml`. If you put `api_key` in that file, `chmod 600` it.

Your standing rules for every project go in `~/.ryter/RYTER.md` (or, without one, Claude Code's `~/.claude/CLAUDE.md` is read, and the skills in `~/.claude/skills` too), and a project's own go in `RYTER.md` at its top. Ryter gives both to the model on every message. Tell it "from now on…" or type `/rules`, and it offers to save the rule: you see the change and say yes before anything is written.

Full usage: [docs/guide.md](https://codevault.sh/zypher-systems/Ryter/blob/HEAD/docs/guide.md).

## How it works

One model works in your files. `Tab` cycles its mode, and the message box shows the mode in its own color:

| Mode | Does |
| --- | --- |
| **plan** | reads and proposes; shows you a plan to approve, adjust or reject; changes nothing |
| **build** | changes your files; your toolchains and the project's containers run, and edits, deletions and publishing ask first |
| **auto** | plans and builds on its own: takes its own plan, works down a todo list, and stops when the list is done, on a question, or on `Esc` |

![The TUI in plan mode, a plan waiting in its panel: Goal, Steps, Files, Risks and How to verify, with approve, adjust and reject below. Plan is the chip on the prompt and the marked mode on the rail, read only, on its own model.](https://codevault.sh/zypher-systems/Ryter/raw/HEAD/docs/screenshots/plan.png)

![The same plan waiting in the window: the plan card with Approve, Change it and Reject, Plan on in the message box and the plan model on its chip.](https://codevault.sh/zypher-systems/Ryter/raw/HEAD/docs/screenshots/window-plan.png)

- **A plan is approved in its own panel.** `y` saves it as `.ryter/plan.md` (and a dated copy under `.ryter/plans/`) and the build starts from that file; outside auto mode, that is the one mode change Ryter makes on its own. Where the work later differs from it, the difference and the reason are recorded in `.ryter/decisions.md`, which every mode reads.
- **Each mode can have its own model** (`/models`). The modes share one conversation, and Ryter says how much a different model has to read when it takes over.
- **Before each build turn Ryter checkpoints your files**, and `/undo` puts them back. `/changes` shows what changed, file by file with diffs, and can undo a single file.
- **`/commit`** drafts the message from the diff and from what the model said about why, and commits the files you choose. Its receipt trailer records the model, the cost and the test result (`Ryter: deepseek-pro-latest · $0.34 · tests ✓ 13 passed`).
- **Every call is priced** as it happens, for the session and for the project: cache reads and cache writes at their own rates, and where the provider states what it charged (SpaceXSI, OpenRouter), that figure. A model with no known price shows `$?.??`, never a fake `$0.00`. Cost stays off the main screen: `/spend` and `$` on an empty prompt show it. Ryter sets no spend limit and never stops or asks on cost.
- **Web search** is a row under the connections in `/provider`: Tavily, your own SearXNG server, or off. The choice is saved, and the session you are in starts using it at once.

Nothing is committed unless you commit it.

## Tasks solved per dollar

Measured on 2026-10-22. The bench's ten tasks, given to Ryter, Claude Code and OpenCode on the same model, `claude-opus-5-5`, each in a fresh copy of the same project with the same brief, scored by hidden tests. All three solved all ten; the difference is the cost.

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

All three failed the same task the same way, which is the model's doing. The runs, how they were made and what they do not show are in [`docs/bench/`](https://codevault.sh/zypher-systems/Ryter/blob/HEAD/docs/bench/README.md); `bench/compare.py` makes another with the tools you have installed.

Run it yourself on Linux: `/benchmark` in the TUI, or `ryter bench --level hard` from a shell, runs the same tasks on your model and key and writes the table under `~/.ryter/bench/`; `bench/compare.py` in this repository runs them through the other tools too.

## CLI

```
ryter                         TUI
ryter-gui [--continue] [DIR]  the window: a new session in DIR (default: here), or its latest; at ~ the project chooser
ryter -p TEXT [--json]        one headless turn
ryter -c -p TEXT              continue the latest session headless
ryter --mode build|plan -p TEXT    (default build)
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

## License

Apache-2.0. See `LICENSE`.
