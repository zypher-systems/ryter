# Ryter user guide

Ryter is a Bring-Your-Own-Key terminal coding harness. One model works in your project, with you. It works in one of two modes at a time, **plan** and **build**, and each mode can run on a model of its own; in **auto** it goes between them by itself.

Linux is the first platform. Release binaries also support macOS, where everything works except the Landlock sandbox and the bench, which are Linux-only. On Windows, Ryter runs under WSL2: the installer sees Linux there and installs the Linux binary, and the project lives in the WSL filesystem like any Linux project. There is no native Windows build, and none is planned before 1.0: the command gate reads POSIX shell words and POSIX paths, and a port of that would be a second security boundary to prove. Nobody has run Ryter under WSL2 yet. Whether WSL's kernel enforces Landlock is untested; `ryter doctor` says whether yours can, and a sandbox profile refuses to start rather than run unenforced.

## Install

Rust 1.88+ (see `rust-toolchain.toml`).

```sh
cargo build -p ryter-cli
./target/debug/ryter --version    # must not open config, keyring, or the network
./target/debug/ryter doctor
```

Put the `ryter` binary on your `PATH` if you want. Data lives in `~/.ryter/` (`RYTER_HOME` overrides).

### Shell completions and the manual page

`ryter completions <shell>` prints a completion script for `bash`, `zsh`, `fish`, `elvish` or `powershell`, and `ryter man` prints the manual page (roff). Both come from the same flag list `ryter --help` prints, so they match the binary that wrote them; write them again after an update.

```sh
# bash
mkdir -p ~/.local/share/bash-completion/completions
ryter completions bash > ~/.local/share/bash-completion/completions/ryter
# zsh: a folder on your $fpath, before compinit runs in ~/.zshrc
mkdir -p ~/.zfunc && ryter completions zsh > ~/.zfunc/_ryter
#   and in ~/.zshrc:  fpath=(~/.zfunc $fpath); autoload -Uz compinit; compinit
# fish
ryter completions fish > ~/.config/fish/completions/ryter.fish
# the manual page: `man ryter` afterwards
mkdir -p ~/.local/share/man/man1 && ryter man > ~/.local/share/man/man1/ryter.1
```

To read the page without installing it: `ryter man | man -l -`.

### Updates

The bootstrap installer authenticates `SHA256SUMS.sig` with the same pinned Ed25519 release key as the updater before checking or extracting the archive. A download mirror cannot supply a different key. It requires OpenSSL 3+; on a Mac with Homebrew OpenSSL, use `RYTER_INSTALL_OPENSSL="$(brew --prefix openssl@3)/bin/openssl"` when running the script. It refuses unsigned releases, including releases from before signing was introduced. Failed verification preserves an existing installation.

A release installed with `install.sh` keeps itself up to date:

- **At launch,** at most once a day, Ryter asks codevault, where its releases are, for the latest published release. Drafts are never offered. Releases after 0.44.3 are built for Linux on x86_64; on arm64 Linux and macOS, an update says the release has no build for that machine and how to build it from source. The check runs off the screen's thread, so startup doesn't wait for it.
- **If a newer release is out,** Ryter installs it in the background and says so in the chat: "Ryter 0.9.1 is installed. Restart Ryter to use it." The Ryter you're running keeps working until you quit it.
- **`ryter update`** checks and installs now, and `ryter update --check` only says whether a newer release is out. `/update` in the TUI, and *Update now* in the window's Settings → Session → *Updates*, do what `ryter update` does without leaving Ryter: the check runs off the screen's thread, a turn can keep running, and the chat (or a notice in the window) says what happened. Restart Ryter to use the new release.
- **`[update] mode`** (or `/settings` → *updates* → *on launch*, or the window's Settings → Session → *Updates* → *At launch*) sets what happens at launch:
  - `install`, the default;
  - `notify`, which says a newer release is out and leaves installing to `ryter update`;
  - `off`, which doesn't check.

  Headless runs (`ryter -p`, `ryter mcp serve`) never check.

Before it installs anything, Ryter checks:

1. **The signature.** `SHA256SUMS.sig` must be an ed25519 signature over the release's `SHA256SUMS`, made with Ryter's release key. Ryter is built with the public half of that key (`release/ryter-release.pub.pem`), so a tampered release, or one signed with any other key, is refused. Releases before 0.9.0 aren't signed and are never installed this way.
2. **The checksum.** The download must match its line in `SHA256SUMS`.
3. **The binary itself.** It must run and report the version the release says, within 10 seconds. A binary that hangs is stopped, along with anything it started, and nothing is installed.

Only then does it replace the installed binary, the way `install.sh` does. The window, where it is installed beside `ryter`, goes through the same checks from its own archive and is replaced with it (a link there is left alone), and its menu entry and icon are written again. Ryter writes the new one next to the old one and renames it into place.

Ryter won't replace itself in these cases, and says what to do instead:

- **A build from source** (`cargo build`, `cargo install`): only binaries the release workflow built update themselves. At launch, and from `ryter update --check`, a build from source is told when a newer release is out and how to update it.
- **A folder you can't write to:** for example, a binary installed under `/usr/local/bin` by another account. The updater never uses `sudo`. Rerun the install script as the account that installed it.

`RYTER_UPDATE_URL` points the check at a mirror (`<url>/latest`, in codevault's shape or GitHub's, and files under `<url>/download/<tag>/`). A mirror's releases must still carry a valid signature from the release key.

### The window

Ryter also runs in a desktop window, `ryter-gui`: the same sessions, modes, gate and config as the TUI, drawn by a web view. `install.sh` installs it beside `ryter` on Linux on x86_64, with Ryter in your applications menu (the entry and icon go under `~/.local/share`), and the updater keeps the two at the same version: updating either updates the other one beside it. `RYTER_GUI=0` installs the TUI alone, as the script does by itself with no desktop session (no `DISPLAY`, `WAYLAND_DISPLAY` or `XDG_CURRENT_DESKTOP`) unless a window is already installed there; `RYTER_GUI=1` installs the window anyway, and refuses a release without it. A window that can't start where it is (WebKitGTK missing) is left out of updates.

An update of the TUI also adds the window when it isn't there yet, so one command brings both programs: at launch, from `ryter update`, or from `/update`. The Ryter doing the update must be 0.62.0 or newer; an older one updates the TUI alone, and the update after that adds the window. It does so only on Linux on x86_64, in a desktop session, from a release that has the window, and only once the downloaded window has run and reported its version. If it can't start (WebKitGTK 4.1 missing, most often), nothing is left behind and the update says why and how to add it later. The added window gets its applications-menu entry and icon under `$XDG_DATA_HOME` (`~/.local/share` by default), as `install.sh` writes them; a folder whose name a menu entry can't carry gets the window without an entry, and the update says so. An update started from the window never adds a missing TUI.

**`[update] window`** decides this: `auto` (the default) adds the window as above, `never` doesn't. A window already installed beside `ryter` is updated either way. Change it in `/settings` → *updates* → *add the window*, or in the window's Settings → Session → *Updates* → *Add the window*; both save it to `~/.ryter/settings.toml` as `update_window`. `install.sh` writes the same key: `RYTER_GUI=0` records `never`, so an update doesn't add a window you turned down (and a later run of the script without `RYTER_GUI` leaves it out too), and `RYTER_GUI=1` records `auto`.

It needs glibc 2.35 or newer and WebKitGTK 4.1, which most desktops already have. When it's missing, the installer says which package to add: `webkit2gtk4.1` on Fedora, `libwebkit2gtk-4.1-0` on Debian and Ubuntu, `webkit2gtk-4.1` on Arch, `libwebkit2gtk-4_1-0` on openSUSE.

```sh
ryter-gui ~/code/myproject              # a new session there
ryter-gui --continue ~/code/myproject   # its latest session
ryter-gui --resume 0193f2c4 ~/code/myproject   # that session (its id, or a unique start of it)
```

`--resume` opens only a session of the project it opens: an id from another project, one that matches nothing, or a start that matches more than one opens a new session instead, with a line at the top saying why. `ryter sessions` (or `ryter sessions --json`) lists the ids. Given with no project, from somewhere that isn't one (your home folder), it says to name the project and opens nothing.

Started from the applications menu (or anywhere outside a project, such as your home folder), it opens on a project chooser: your recent projects, newest first, or a folder you type or pick with *Browse*. Each project opens in a window of its own, and *Open project* in the palette (`Ctrl+K`, then `open`) opens another one.

To build it from source instead, you need WebKitGTK 4.1's development files (`webkit2gtk4.1-devel` on Fedora, `libwebkit2gtk-4.1-dev` on Debian and Ubuntu): `cargo build --release -p ryter-gui`. A build from source doesn't update itself.

What it has:

- the conversation as it streams, with each tool call in a row and an edit's changes open. Replies render to the TUI's markdown: headings, quotes, lists, strikethrough, `code`, tables (a backtick never moves a cell's edge; `\|` is a pipe in a cell) and code blocks, highlighted by the same highlighter and palette slots as the TUI's, in the window's dark or light theme. Each code block has *Copy*, and so does each message (hover its header). A link opens in your browser after a check (http, https and mailto only), never in the window. A file a reply names (`src/main.rs:42`, or `Cargo.toml` in a code span) and the file on a read or edit row are links: a click opens the file read-only, highlighted, at that line, with *Open in editor*. That uses `$VISUAL`, then `$EDITOR`, the first that opens a window of its own (a terminal editor such as vim or nano is passed over, since the window has no terminal), and the system's opener (`xdg-open`) otherwise, except for a file the opener would run or show as a page (a launcher, a script, an executable, HTML), which needs `$VISUAL`. A file too long to colour (2000 lines, a line over 4000 bytes, or 256 KB) is shown plain, and the viewer shows at most 512 KB or 20,000 lines. Only the project's files open, never a secret one (`.env`, keys, credentials, `~/.ryter/` apart from your own `~/.ryter/RYTER.md` once the Context sheet lists it); a file outside the project opens only when the Context sheet listed it (your rules files);
- plan, build and auto: the switch under the message box, or `Tab` with the box empty;
- the model chip, which names the model the mode you are in runs on and lists the models of your connections; one chosen there is every mode's, as `/model` in the TUI, and a mode that had its own follows it. The list shows each model's context window and its prices, sorts by list order, name, context or price, and scrolls through every model a connection lists (an OpenRouter list of 500 and more included). Where the list stands (from the cache while a fresh one downloads, or why it didn't come) shows above it. `↑↓` in the filter move through the rows and `Enter` takes the highlighted one, as in `/models`. *Use model id…*, under the list, takes an id the list doesn't carry: type it in the filter, then click the row or `↓` to it and press `Enter` (with nothing listed matching, `Enter` takes it straight away);
- a question from the gate as a card in the conversation, answered with its buttons, or `Enter` (yes), `Shift+Enter` (yes for the session) and `N` (no) with the box empty, and `Esc` (no) while the card itself has the keys (in a plan's change field, `Esc` closes the field); an `Enter` within 200 ms of the last one is the key still held, and answers nothing. A permission card has *No, and say why…*, the TUI's `n` and its reason line: it opens a text field on the card, and `Enter` there (or the button again) sends the no with what you typed, which the model reads word for word as `the user said no: <reason>`; an empty field is a plain no, and `Esc` is a plain no. `N` with the box empty stays a plain no. A card for a command has *Make this a rule…*, the TUI's `r`: Settings opens on *Permissions* with the same pattern the TUI would draft in the add-rule field, to check, give an answer and *Add*; the card waits for its own answer;
- sudo's password prompt;
- `@` in the message box, which lists the project's files under the text as the TUI does (`↑↓`, `Tab` or `Enter` to complete, `Esc` to close; see "Naming files with `@`"), and a sent message shows the files it named as chips;
- the project's sessions on the left, pinned ones first, fifty at a time with *Show more* under them, and the archived ones folded under *Archived* at the bottom. The box above them finds a session by its title; a word no title has is looked for in what was said (see *Finding things* under [Talking to Ryter](#talking-to-ryter)), each session it is in listed with up to three of its places, the words around each one and the turn. A click on one opens that session with `Ctrl+F` on the words. Each row's `⋯` menu has *Rename…*, *Pin* or *Unpin*, *Archive* or *Unarchive*, *Fork*, *Export…* and *Delete…*, on any row, not only the session open now;
- `Ctrl+F`, a find strip above the conversation: what you type is marked wherever it is in your messages and the model's replies (not in tool rows), with how many there are; `Enter` goes to the next, `Shift+Enter` to the one before, round the ends, and `Esc` closes it without stopping a turn;
- the rail on the right: the modes, the context gauge, the todo list and the uncommitted files;
- on each of your messages, *Edit and resend*, *Rewind to here* and *Fork from here* (see [Rewind, fork and export](#rewind-fork-and-export)).

Typing while a turn runs steers it, as in the TUI, and *Stop* stops it. *Queue* beside *Steer* (or `Alt+Enter`) holds the message instead, until the turn is done: each held message is a numbered chip above the box, sent in order as a turn of its own when the one before it ends, and its `×` takes it off before it goes. `Esc` drops the newest held message, one per press, as in the TUI, and with none held stops the turn. Words only: images and PDFs in the tray wait for the next message you send. A new session or a resume drops what is still held, and says how many. `Ctrl+N` stays a new session in the window. The window takes inbound MCP prompts when `[mcp] inbound` is on.

The title bar's *Commands* (or `Ctrl+K`, or `/` in an empty box) lists every command the TUI has. In the window, these work: new, rename, fork, export and delete a session; undo and redo; rewind; *Changes*, comparing with the last build turn, the last commit, a turn of yours or a checkpoint in its undo history, where a file or one change can be put back; *Commit*, with a drafted message and the receipt; the context breakdown and *Compact*, with the session's last cache miss and why; *spend*, the Spend sheet (also the cost chip in the title bar; see [the spend review](#spend)); *btw*, a side question; the tools mode (also on the rail, under *Build*); and *Stop it* when Ryter started the project.

The title bar's *Settings* has what the TUI's panels have: connections (use, add, remove, set a key, test) and web search; one model for every mode or one each, and each model's reasoning level; rounds, the tools mode, the start mode, the sandbox, updates, web tools, Claude Code's files, receipts and inbound MCP; permissions; hooks; MCP servers and client tokens; your skills and commands, edited in the window; your rules and the project's; the doctor; storage and its cleanups; and the window's theme (dark, light, or the system's). An OpenRouter connection has *Routing…*: which hosts serve it, the order they're tried in, what they may keep, and the most to pay. *Benchmark* runs the bench's tasks on the models you pick, with the `ryter` binary beside the window (or on `PATH`), and shows each task as it goes; the table lands under `~/.ryter/bench/`. Each saves to the same file in `~/.ryter` as the TUI's panel. Both read and write the same `~/.ryter`, so a key set in the TUI works in the window. Run one at a time in a project.

## Keys and connections

SpaceXSI, OpenRouter, Anthropic and OpenAI are compiled in as equals. Other servers speaking OpenAI's chat completions or Anthropic's Messages are user connections (`openai_compat`, `anthropic`).

| | SpaceXSI | OpenRouter | Anthropic | OpenAI |
| --- | --- | --- | --- | --- |
| `kind` | `spacexsi` | `openrouter` | `anthropic` | `openai` |
| Base URL | `https://api.x.ai/v1` | `https://openrouter.ai/api/v1` | `https://api.anthropic.com/v1` | `https://api.openai.com/v1` |
| Wire | Responses (default) | Chat Completions | Messages | Responses |
| Env | `XAI_API_KEY` | `OPENROUTER_API_KEY` | `ANTHROPIC_API_KEY` | `OPENAI_API_KEY` |
| Default model | `grok-4.6` | `anthropic/claude-sonnet-4.6` | `claude-opus-5-5` | `gpt-6.1-sol` |

SpaceXSI was xAI, then SpaceXAI; a config, a mode row, a session or a saved key that still says `spacexai` loads as `spacexsi`.

Credential order per connection: TOML `api_key` → `env_key` → the stored key → well-known env (`XAI_API_KEY`, `OPENROUTER_API_KEY`, `ANTHROPIC_API_KEY`, `OPENAI_API_KEY`).

**Which connection a session starts on.** `--connection` as given; otherwise the one the last session used, then `default_connection` in `config.toml`, the first of those that has a key. When neither has one, the first connection in the config that does: a first run with only `OPENROUTER_API_KEY` exported starts on OpenRouter with its default model, not on the built-in default without a key. A local server counts as keyed. With no key anywhere the default stands and the screen says so. The *All modes* model named with a connection (`[orchestrator] connection`) is that connection's id and is not asked of another; named without one it applies wherever the session starts.

**A first run with no key anywhere opens `/provider` by itself**, with a line saying what to do: pick a connection, press `k`, paste the key. Esc closes it; the session is there behind it, but no turn can run until a connection has a key. With a key on any connection, nothing opens, and the session starts on a keyed connection as above.

A search provider's key is stored the same way under the provider's name. In the TUI, `/provider` has a **web search** row under the connections: Enter on it chooses Tavily, SearXNG or off, and choosing Tavily goes straight to the key prompt (`k` on the row later re-enters it). The typed forms work too: `/provider set-key tavily`, `ryter connections set-key tavily`, or `TAVILY_API_KEY` in the environment. See [Web search](#web-search).

**Reasoning.** Each model has a reasoning level you choose: **Tab** on a model in `/models`, for any seat, steps it through `auto → low → medium → high → model's own`. The model card shows the level in use (`reasoning  auto · medium`). The choice follows the model into every mode that uses it, and is saved to `~/.ryter/reasoning.toml`; `[model_reasoning]` in `config.toml` does the same by hand, keyed by model id.

**Auto** means Ryter picks by mode: `high` for the plan mode, `medium` for build. `[reasoning_effort]` overrides that per mode (`build`, `plan`), as do the *reasoning effort* rows of `/settings` and Settings → Models in the window. **Model's own** sends nothing. Beware: with no setting, some models think for minutes before acting. The level is sent to OpenRouter and OpenAI connections as their reasoning effort, and to Anthropic as adaptive thinking at that effort (Claude 4.6 and later) or a thinking budget (older Claude models).

**Which host serves you on OpenRouter.** OpenRouter serves one model from several hosts, and their prices for the same model differ by an order of magnitude: on a bench run in October 2026 every one of Ryter's calls to GLM 5.3 landed on a host charging $2.10 per million input tokens while another tool's calls, on the same account and model, landed on one charging $0.08. OpenRouter's own choice is not the cheapest, and Ryter leaves that choice to OpenRouter unless you make it. Press `r` on the OpenRouter row in `/provider` to set the rules: a form of OpenRouter's `provider` object, one row per field with a line under each saying what it does, `←`/`→` for a choice, Enter to type a list or a figure, `^s` to save. The rules go to `~/.ryter/routing.toml`, the row then says the rule in a word (`cheapest host`), and the next call carries it. The same table can be written under the connection's row in `config.toml`, which the saved file lays over; a trusted project's own `.ryter/config.toml` table lays over both, so a project that pins its host (a bench arm) gets that host; a project row without a `routing` table leaves the rules alone, and an empty table clears them for that project. Clearing on the screen is saved too, as an empty table, so a table in `config.toml` does not come back on the next launch. Either way it is sent with every request as OpenRouter's `provider` object, every field under OpenRouter's own name, so [its routing documentation](https://openrouter.ai/docs/provider-routing) applies:

```toml
[connections.openrouter]
kind = "openrouter"
base_url = "https://openrouter.ai/api/v1"
api_backend = "chat_completions"
env_key = "OPENROUTER_API_KEY"
default_model = "anthropic/claude-sonnet-4.6"

[connections.openrouter.routing]
sort = "price"                           # cheapest host first; or "throughput" (fastest), "latency" (first token soonest)
quantizations = ["fp8", "bf16", "fp16"]  # but not a host that serves a lossier quant
# max_price = { prompt = 0.5, completion = 2 }   # dollars per million; the request fails rather than run dearer
# preferred_min_throughput = 80          # tokens per second, a preference; or { p50 = 80, p90 = 40 }
# preferred_max_latency = 2              # seconds to the first token, likewise
# order = ["baseten", "fireworks"]       # hosts to try first, by OpenRouter's slug
# allow_fallbacks = false                # and no other when those fail
# only = ["baseten/fp8/us"]              # the only hosts allowed; an endpoint slug names its region
# ignore = ["wafer"]                     # hosts never used
# zdr = true                             # zero-data-retention endpoints only
# data_collection = "deny"               # no host that keeps or trains on prompts
# require_parameters = true              # only hosts that take every parameter Ryter sends
# enforce_distillable_text = true        # only models whose terms allow distilling their text
```

The example is the setting we would start from: the cheapest host that serves the model at 8-bit precision or better, which would have cut that run's bill by most of the gap. `sort = "price"` alone also takes 4-bit hosts, which are cheaper still and may cost accuracy on hard work. The fastest host is `sort = "throughput"`, the soonest to answer `sort = "latency"`, and the two `preferred_` figures keep the sort you chose while asking for a floor on speed. `max_price` is the one bar among them: a request that no host under that price can serve fails and says so, where a preference is still served by the best host there is. There is no region field: a host's region is part of its endpoint slug in `order`, `only` and `ignore` (`baseten/fp8/us`, `google-vertex/us-east5`), and keeping every request in one region is a base URL on OpenRouter's business plans (`https://us.openrouter.ai/api/v1`, `https://eu.openrouter.ai/api/v1`), which the connection's `base_url` takes. A `routing` table in `config.toml` on a connection that is not OpenRouter's is refused at startup (one in `routing.toml` is skipped and said), as is a word OpenRouter has no such value for (a sort, a partition, `data_collection`) or a price below zero; the host and quantization lists are passed as written, since OpenRouter adds to them. The host that served each call is recorded with its cost: `/spend` lists a row per connection and host under *by host*, `ryter spend` says `via <host>` on each line, and `spend.jsonl` carries it as `host`. OpenRouter's `:floor` and `:nitro` suffixes on a model id do the same as `sort = "price"` and `sort = "throughput"`, and a model id typed into `config.toml` or `--model` is used as given, but the `/models` picker cannot choose them, since OpenRouter does not list them as models.

Where a saved key (`/provider` set-key, `ryter connections set-key`) is stored: on **Linux**, `~/.ryter/keys/<connection>`, readable only by you (mode 0600). Linux's kernel keyring is in memory and doesn't survive a reboot, so it isn't used to store keys. On **macOS**, the keychain (`service=ryter`, `account=connection:<name>`), falling back to the file if the keychain refuses.

If `config.toml` contains `api_key` and is group/world-readable, Ryter refuses to start until the mode is `0600`.

First launch writes `config.example.toml` to `~/.ryter/config.toml` if that file is missing. Precedence, high wins: CLI flags > `RYTER_*` env > the sidecars the screens save their lists to (`modes.toml`, `mcp.toml`, `hooks.toml`, `connections.toml`) > trusted project `.ryter/config.toml` > `~/.ryter/settings.toml` (what `/settings` and the window's Settings save) and `~/.ryter/models.toml` (model windows, prices and the price catalog) > `~/.ryter/config.toml` > built-ins. A value chosen in either screen is saved to the sidecar, never to `config.toml`, and wins over what `config.toml` says until it is changed there again in a screen.

`--connection` / `/provider` pick the endpoint. In the TUI, `/` then arrows + Enter runs the highlighted command.

```
/provider                    floating list; Enter selects
                             no key → paste it in the same window; * marks a saved key
                             selected provider becomes the default
/models                      floating list; type to filter, arrows, Enter
```

CLI:

```
ryter connections                         list
ryter connections add NAME --kind openai  user row in ~/.ryter/connections.toml
ryter connections remove NAME             user rows only (built-ins stay)
ryter connections test NAME               list models (needs a key)
ryter connections set-key spacexsi
ryter models [connection]
```

`/settings` edits rounds a turn, check rounds, the project map's size, each mode's reasoning effort, the scout (its model picked from the models' list, and its rounds a question), sandbox, inbound MCP, `[features] web` (on by default), the colors and the rest of `[ui]`, and persists them to `~/.ryter/settings.toml`. The window's Settings saves the same values to the same file: Session has check rounds, the map, the scout; Models has each mode's reasoning effort; Appearance has the terminal colors. Sandbox changes apply on the next launch.

### Corporate networks: a CA file and a proxy

Every request Ryter makes (the model providers and their model lists, `web_fetch` and `web_search`, `check_package`, update checks, the models.dev price catalog, HTTP hooks) is built from one place with the same trust and the same proxy:

- **Trust.** The roots bundled with Ryter, plus your system's certificate store (read in pure Rust, so the static Linux build reads it too; when `SSL_CERT_FILE` or `SSL_CERT_DIR` is set, that file or folder is read in place of the store, as OpenSSL does), plus a **CA file** you name: a PEM file (one certificate or many) or a single DER certificate. A network that inspects TLS signs every site with its own CA; name that CA's file and Ryter trusts it. `~/` is your home folder. A certificate that can't be read is left out and counted, never fatal.
- **Proxy.** With nothing set, Ryter uses `HTTPS_PROXY`, `HTTP_PROXY`, `ALL_PROXY` and `NO_PROXY` from the environment. A **proxy** you set (`http://proxy.corp:3128`, with `user:password@` if it needs them; a bare `host:port` is taken as `http://`) is used for every request instead, and `none` turns every proxy off, the environment's too. **No proxy** lists the hosts, domains (`.corp.example`), addresses and ranges that go direct, and replaces `NO_PROXY`. Only `http://` and `https://` proxies are supported. A password in the proxy is shown as `***` in both screens and in the doctor; leave it as `***` to keep the saved one. `settings.toml` is written mode 0600, owner only, since it can hold that password.

Set them in the TUI's `/settings` under *network* (*CA file*, *proxy*, *no proxy*: Enter to type, Enter to apply, Ctrl+S to save), or in the window's *Settings* → *Connections* → *Network* (*Save*). Both save to `~/.ryter/settings.toml` under `[network]`, never to `config.toml`; an empty row is none set. The file is read and the address checked before anything is saved, and a save applies at once: the session's next request uses it, no restart. `config.toml` may name them too (`[network] ca_file`, `proxy`, `no_proxy`); a project's own `.ryter/config.toml` may not, since a CA or a proxy from a repository could read every request (it is ignored, and said).

The doctor reports what is in use: *tls roots* (how many bundled, from the system store or `SSL_CERT_FILE`, and from the CA file, or why the CA file is not used), *proxy* (the address and where it came from, its password hidden, and what goes direct), and *reach* for the active connection.

## Talking to Ryter

`ryter` on a tty opens the TUI: the workspace.

**The workspace** puts `RYTER` on the top bar and the conversation under it, reading from the left edge. One rail sits at the right from 100 columns: the project and its branch, the modes (the one you are in with its model, what it may do and its turns; the others with their model and cost), the turns, then the context gauge, the spend, the uncommitted files and the plan; `F2` or `^b` hides it. The rail is a readout: a click on a mode row puts that mode on, and the keys stay on the prompt. Mode names on this screen are capitalized. `Tab` goes plan, build, auto. `/` opens the command palette; the modes are described in `/models` and the saved sessions are `/sessions`. `[ui] nerd_font = true`, or `RYTER_NERD_FONT=1` when that key is absent, draws a few marks as Nerd Font icons. `[ui] caps` rounds the ends of the mode chip with the Powerline half-circles: `auto`, the default, does so in kitty, WezTerm, Ghostty, iTerm2 and Windows Terminal, which draw those glyphs themselves, and whenever `nerd_font` is on; `round` and `square` decide it by hand, and `square` stays square with a Nerd Font. The terminal is asked once, when Ryter starts.

The mode that is on sets the screen's one accent color: plan is blue, build green. Everything else stays the same under every mode. The rail names each mode in its own color; on the conversation the mode that is on is the one colored thing.

- **The rail** runs down the right from 100 columns, 28 columns there and 44 from 132, a dotted hairline between it and the conversation. Its blocks, top to bottom:
  - **the head**: the folder and the branch on one row.
  - **modes**: `MODES`, then every mode. The one you are in is marked `┃` and has three rows: its name, its model, and what it may do with its turns so far. The other is one row: name and model. `Turns` is a row of dots, one for each turn taken, in its mode's color. When `.ryter/plan.md` exists, a row names it with its day and heading.
  - **context**: a line gauge, then the tokens used of the window and the percentage. The line is in the mode's color until the window runs short. It is the same gauge the panels have: one line, filled as far as the figure goes.
  - **changes**: what is uncommitted, a file a line with its lines added and removed; `nothing uncommitted`, or `no repository here`.
  - **plan**: the plan's steps, when it has them. The plan's file is named under the modes.
- **The prompt** sits in a rounded box at the foot of the conversation's column, the width of that column, after the mode's name as a chip with round ends. The keys that matter now are on the last row.

The conversation starts under the top bar and reads from the left edge, two columns in where the column is 90 wide or more; lines wrap at 112 columns, and what width is spare past them is blank. Under 100 columns the rail folds away and the last row becomes a status line: the mode working, its model, the context gauge, then the keys. `^b` or `F2` hides and shows the rail; `[ui] panel = false` starts with it hidden. A screen too short for every row gives up the rail's rows in order (the files list, the `Turns` row) before the blocks go. A panel comes in one of three widths (60, 78 or 110 columns), so two opened one after the other sit in the same place; one too wide to fit beside the rail, such as `/models`, takes the conversation's width while it is open. A panel floats over the conversation and stops at the prompt, and while one is open the last row is quiet: the panel's own last row names its keys.

**The opening screen.** A fresh session opens on a welcome in the conversation, a line for the mode you are in (`Start with a plan.`, `What are we building?`) and a sentence on what to ask for. It gathers itself as the screen comes up, it is drawn, not sent, and it is gone once there is a turn.

The rest of the screen:

- **One reading column on a timeline**, at most 112 columns wide, at the left. Each question starts with its time and `●`. The model's text hangs off `◆`, each tool step off `├─` (`edit   src/config.rs        +9 −1`, `run    npm test        ✓ 4 passed  2.1s`; a step's time is shown once it is a second or more), and edits show as full-row green and red diffs.
- **Every turn closes with what it came to**, measured by Ryter: `╰─ ✓ 5 tools · 2 files (2 changed, +3 −0) · 1 command (1 ok) · 7.9s`. What it cost is on `/spend` and the `$` drawer: no money figure is on the main screen.
- **Finished turns fold to one line:** what was asked, and at the row's end what it came to, without the time, ending in `▸`. The newest turn stays open. `^o` opens every turn and every edit whole, and folds them again.
- **`$`** on an empty composer opens the **spend drawer** above it. It shows this turn, the session, and the project side by side, with spend by mode for the session and the project, and, once the session has made a call, its cache hit rate, median time to first token and tokens per second (the [spend review](#spend)'s line). `⏎` opens the full `/spend` table.

Every message is a left-aligned block under a speaker header — your name (from `[ui] username`, then `git user.name`, then `$USER`), the model name, `· system`, or a one-line tool row (`· read_file  path  0.1s`). Markdown renders with headings, lists, quotes, tables, and fenced code with syntax highlighting and a line-number gutter. Long model turns end with a summary line (`3 tools · 12.4k tok · 0:42`).

**Edits show what changed.** A `write` or `search_replace` row shows the change itself: numbered lines with two lines of context, added lines on a green row and removed ones on a red row, highlighted like the file. The numbers are the file's own, measured by the tool against the file on disk. A long edit shows its first 12 rows and says how many more there are; `^o` shows every edit whole, and `/changes` has the full diff of the turn or of everything uncommitted. The turn's closing line counts the real lines added and removed. In 16 colors and `NO_COLOR` the text carries the color, or the `+`/`-` sign alone.

**Several edits in one call, and a patch across files.** `search_replace` takes `edits`, a list of `old_string`/`new_string` pairs for one file, made in order, each on what the one before left, in one write with one diff on its row; if any of them does not apply, none is made and the model is told which one and why. A change that spans files (a rename, a signature and its callers) is one `patch`: each file's path and its edits. Ryter checks every edit against the files as they are, and takes the gate's word on each file, before it writes anything, so an edit that misses, a secret file, a file outside the project or a file named twice changes nothing. Then each file is made as an edit of it alone: through the gate, which asks where an edit would (`[permissions] edit = "ask"`), through your hooks, where a `PreToolUse` hook on `search_replace` sees each file, and onto the screen as its own row with its diff, under the patch's row. If a file is refused once the patch is under way (a no to its question, a hook's deny, Esc), the files made before it are put back as they were, and each row says so. A file that changed after the patch wrote it (you editing it while a later file's question waited, a hook, another program) is left as it is, so nothing you did is lost, and the model is told which file to read. A hook that ran on a file put back has run all the same. The patch counts toward the turn's checkpoint, so `/undo` takes it back like any edit. Up to 20 files in one patch and 50 edits a file.

**A rewrite needs a read.** `write` over an existing file is refused unless the model has read the file as it is now: never read this session, or changed since the model last read or edited it (by you in your editor, by a formatter, by a command), and the tool says which and tells it to read the file first or use `search_replace`. A `search_replace` whose quoted lines are not found says plainly when the file changed since the model read it, instead of "may have changed". What the model has seen is remembered by the file's size and modification time, per session, and only once a read has returned some of the file (an offset past the end is an error, not a read); a new session (`/new` too) starts with nothing seen, and what the scout read for a mode does not count as the mode having read it. Your edits between turns are therefore never overwritten unread.

Type a message and press `Enter`. `Shift+Enter` (or `Alt+Enter`) inserts a newline; paste is bracketed so multi-line text lands in one message. While a turn runs, `Enter` steers it: the model gets the message at its next round, after the tools it is running, and goes on with it in mind, without the turn ending (the prompt's edge says `steering` until then, and the message shows in the chat where the model took it). A message the model had no round left to take is sent as the next message when the turn ends. `Ctrl+N` instead holds the message until the turn is done and sends it then (`queued`). Press it again for more: each held message is sent in order as a turn of its own, the next when the one before it ends, and the edge says how many wait (`3 queued`). The held messages are listed at the head of the prompt, oldest first, one numbered line each (`1 fix the tests`; past three, the last line counts the rest). `↑` on an empty prompt takes the newest back into the prompt to change, and `Ctrl+N` holds it again, at the end; `Esc` drops the newest, one per press, before it stops the turn (`^c` stops the turn at once). A stopped turn says `stopped` in the chat, in both screens (the TUI said `cancelled` before 0.74.0); a turn the round cap, a model going round in circles or the output limit stopped says which, in the same words in the TUI, the window and `ryter -p`. The window holds messages the same way, by the same rules (its *Queue* button, or `Alt+Enter`). With nothing held, `↑`/`↓` on an empty composer walk prompt history.

**Naming files with `@`.** Type `@` in the message box and a list of the project's files opens above it in the TUI (`Files`) and under the text in the window. It narrows as you type: a path's start (`@src/ma` finds `src/main.rs`), a file's name, a folder's, or the letters in order. `↑↓` move, `Tab` or `Enter` puts the highlighted file in the message, and `Esc` closes the list and keeps what you typed. The list holds what grep searches: what `.gitignore` names is left out, and so are the files the gate keeps secret (`.env`, keys, credentials), which are never offered. The project is walked in the background, so typing never waits for it; in a very large project the list holds the first 20,000 files, and a file past those is still offered once you type its folder (`@kernel/sched/`). When the message is sent, what you typed is kept, and Ryter adds a short block after it for the model that names each file: `@src/main.rs#L20-45` names lines 20 to 45 (`#L20` one line). `@+src/main.rs` also attaches the file's contents (the lines alone with `#L`), read as the model's own `read_file` reads, through the gate and the project's hooks (a `PreToolUse` hook that denies the read denies the mention's too). So an attached file counts as read, and the model may rewrite it without reading it again. A secret file is refused, typed by hand or not: the block says so, and nothing of it is read or sent. A file outside the project is refused too. A word that names no file, such as `@channel`, is left as a word. In the window, the files a sent message named show as chips in its bubble, `+` for those attached. In headless (`ryter -p`) and from inbound MCP, `@` mentions in the message are read the same way.

**Images and PDFs.** A message can carry images (PNG, JPEG, GIF, WebP) and PDFs as well as text. Headless, `ryter -p "what is wrong with this layout?" --image shot.png` sends one; repeat `--image` for more. The model's own `read_file` returns an image or a PDF as itself, not as bytes: the tool's line says what it is (`shot.png: PNG image, 1280×800, 212 KB. It follows as an image.`), and the image follows it. An MCP tool that answers with an image (a browser's screenshot) is passed through the same way.

- **Where they go.** Anthropic's wire takes images and PDFs. Chat Completions, OpenRouter included, takes images; a PDF there is a line saying so, since Ryter has no PDF text reader (`pdftotext file.pdf -` prints one's text where it is installed). OpenAI's and SpaceXSI's Responses wire takes neither yet: its image parts wait on a provider proof (#134), and an image sent there gets the refusal below.
- **The model is yours to choose.** A model that doesn't take images refuses the message with a plain line, `glm-4.6 doesn't take images; choose a model that does in /models`, and nothing is sent or kept: change the model and send it again. Ryter never switches the model for you. It knows a model reads images when the connection's model list says so (OpenRouter's), when the models.dev catalog does, or when it is a Claude from 3 on; a model nothing says anything about is sent the image, and a provider that refuses it says so. An image already in the conversation, or one a tool returns, reaches a model that can't take it as a line in its place: `[image omitted: shot.png, 212 KB]`.
- **Limits.** An image is sent up to 3.8 MB (5 MB once encoded, the most Anthropic takes) and 8,000 pixels a side; a PDF up to 10 MB and 100 pages. A bigger file is refused with its size or its page count. One request carries up to 20 MB of images and PDFs once encoded: attachments that come to more are refused, and in a long session the newest go while older ones are sent as a line saying they were left out.
- **Cost.** What an image costs is what the provider reports, and the spend counts it like any input. Before it is sent, the context gauge counts each image at the larger of Anthropic's estimate (width × height / 750 after the long side is scaled to 1,568 pixels, at most about 1,600 tokens) and OpenAI's (85 tokens plus 170 for each 512-pixel tile, after the image is fitted in 2,048 and its short side in 768), and a PDF at 3,000 tokens a page. `/context` shows them on a row of their own, *images and PDFs*.
- **Compaction** keeps the images sent with your newest message and drops the older ones, each to a line: `[image: shot.png, 212 KB — dropped by compaction]`.
- **In the terminal.** `^v` attaches the image on the clipboard (`Alt+V` too, for a terminal that keeps `^v` for itself, such as Windows Terminal). Ryter reads it with `wl-paste` on Wayland and `xclip` on X11 (`pngpaste` on macOS); with neither installed, the line says which to install. A whole path pasted into the prompt (absolute, `~/` or `file://`), which is what a terminal pastes when you drop a file on it, attaches that file when it names an image or a PDF that exists; a relative path pasted into a sentence, or a path pasted after `/attach `, stays text. `/attach <path>` attaches a file from the palette from the palette (relative paths start at the project's folder). Each file is a chip on the prompt's first row, `[image 1] shot.png · 212 KB`, and goes with the next message you send, even one with no words. `Backspace` at the very start of the prompt takes the last chip off, and `^c` or `Esc` on the prompt clears the chips with the text. While a turn runs, a message with chips waits in the prompt, chips and all, and the line says so: images go with a new message, never a steer or a queued one. A model that doesn't take images refuses the message before anything is sent, and its chips and words come back to the prompt, to send again once you've chosen another model in `/models`. The conversation shows what each message carried under its words, `[image: shot.png · 212 KB]`, and the same line under a tool's row when the tool returned an image (under the folded `look` row for a `read_file`).
- **In the window.** Paste an image into the message box (`Ctrl+V`), drop image or PDF files anywhere on the window (the box's border turns dashed while one is over it), or press the paperclip beside the mode switch to choose files in the system's dialog; the palette's `/attach` opens the same dialog, and `/attach <path>` takes a file from the project (`~/` and quotes work). Each file waits above the box as a chip, `[image 1]` or `[pdf 2]`, with its thumbnail and its name and size on hover; its `×` takes it out, and `Backspace` in an empty box takes out the last one. `Enter` sends the files with what you typed, or alone. Your message shows its images under your words, and a tool row that returned images (`read_file` on a PNG, an MCP tool's screenshot) shows them under the row; a click opens one full size. A resumed session shows them the same way. The window reads every file itself, by its first bytes and within the limits above, whatever the clipboard called it. When the page finds no image on the clipboard, the window reads the system clipboard as the TUI does, with `wl-paste` or `xclip`, and says which to install if neither is there. Files don't go into a running turn: a message sent while one runs is words only, so wait for the turn or stop it. A model that refuses the files gives them back, with your words in the box, to send again once you have chosen another model.

`/` opens the **command palette**: fuzzy-matched, grouped by category, with a description and keybinding column. `Enter` runs the command, `→` opens its panel, `Tab` completes. Every configuration command opens a **panel** — a bordered popout with a title, status, and legend line — and panels stack: one opened from another sits on top, and `Esc` closes one level.

**One moving row.** While a turn runs the conversation ends on a row that moves, under the model's name: a square turning through its quadrants in the mode's color, then what the model is doing with a band of light crossing the words (`◰ thinking · 1:40 · 12k tokens`, `running cargo test · 0:03`, `waiting for the model · 0:42`, `waiting for you · allow?`). `^r`, or a click on that row, opens the turn's reasoning as a pane right under it, dim and following its tail (`Alt+PgUp`/`Alt+PgDn` scroll it); after the turn the pane sits under the turn's closing line, and `^r` or a click on its header closes it. While a model has sent nothing yet the pane says so, `waiting for the model · nothing streamed yet`, since some models think on the server and send nothing until they answer. Reasoning is display-only — it is never saved or sent back to a model. `[ui] reasoning` is `collapsed` (the row alone, the default), `expanded` (the pane open) or `off` (closed until `^r`).

**A busy model is unmistakable.** While a turn runs, the header's state word is in the mode's color and the conversation ends on a row that moves: `◳ thinking · 1:40 · 12k tokens` while reasoning streams, `writing` while text does, `running cargo test · 0:03` while a tool runs, `waiting for the model · 0:42` when nothing at all has arrived for three seconds, and `waiting for you` while a prompt is open. A long `bash` (or a `run_project` shell step) shows its newest lines under that tool row while it runs, so a busy command looks alive; the finished summary replaces them when it ends. The status row goes when the turn ends and its closing line takes its place. A model that sends its tool calls in one message (twenty files written in a row) shows each as it runs, a row a frame.

**Scrolling.** The transcript follows the bottom until you scroll up (`PgUp`, `Shift+↑`, or the mouse wheel over the chat); then it holds still and the scrollbar turns amber. `Ctrl+End` reattaches. `Ctrl+↑`/`Ctrl+↓` jump between turns. While detached, a sticky header at the top of the chat keeps the in-flight user message in view.

`/sessions` (alias `/resume`) is one browser for this directory’s sessions: `Enter` resumes, `r` renames, `d` deletes (it asks; `Enter` deletes, `n` keeps), `f` forks the session picked and goes on in the fork (it asks; `Enter` forks, `n` keeps), `x` exports it (`m` markdown, `j` json), `p` pins or unpins it and `a` archives it or brings it back (each asks; `Enter` says yes and `Esc` keeps, and every letter after `p` or `a`, `y` and `n` too, goes into the filter, so `python` or `android` is typed as written); any other letter after `f` or `x` goes into the filter, so typing `fix` still finds “fix login”, `n` starts a new one. Pinned sessions come first in the list, marked `pin ·`; archived ones leave it, and `Tab` lists them instead (and the rest again). Deleting a session removes its folder and its pages; its checkpoints stay in the repository, and `/storage` finds them. `ryter sessions` and `ryter resume [id]` are the CLI equivalents, and `ryter sessions export <id>` writes one out (see [Rewind, fork and export](#rewind-fork-and-export)).

**Finding things.** A word typed into the sessions filter that no title matches is looked for in what was said: the sessions of this project only (never another folder's), newest first, each hit with the words around it and the turn it was in. It reads your messages as you typed them and the model's answers, case-insensitively; tool output, the mode's note and compaction summaries are not searched. There is no database: each session's text is read from its transcript and kept in memory until the transcript changes, and nothing is written anywhere else. In `/sessions` the hits are listed instead of the sessions, two rows each (the session's title, the turn and who said it, and under it the words around the match, the match picked out); `Enter` opens that session with `Ctrl+F`'s bar on the word, at that match. Inside the open conversation, `Ctrl+F` opens a find bar on the chat's last row: type the word and every match in sight is marked, the one the bar is on in the warn color, with `3 of 12` beside it. `Enter` or `↓` jumps to the next match and `Shift+Enter` (or `Alt+Enter`) or `↑` to the one before, round the ends; after `Enter`, `n` and `N` do the same, and any other letter goes back to typing. A jump scrolls the match into sight and opens its turn when it was folded. The chat's scroll keys still scroll, `Ctrl+F` goes back to typing, and `Esc` or `^c` closes the bar. It reads what was said, as the sessions' search does: not tool rows or notices. A session can be **pinned**, which keeps it at the top of the list and out of every `/storage` cleanup, or **archived**, which moves it out of the way: it is listed apart (under `Tab` in `/sessions`, under *Archived* in the window), still searched (its hits say `archived ·`), and nothing is deleted. Neither counts as a use, so neither moves the session in the list or resets its age. Nothing is ever removed on its own.

**Session titles.** A session is named after its first message. `[ui] session_titles = "plan"` names it after the approved plan's goal line instead, once a plan is approved (the first line under the plan's `Goal` heading; no model is asked), and after its first message until then. A name you give a session yourself is kept: no automatic title replaces it, and renaming it to nothing gives the naming back. The setting is a row in both screens (*session titles* in `/settings`, Settings → Session in the window), saved to `~/.ryter/settings.toml`.

**Approving.** When the build mode needs your yes, a card opens in the conversation's column, between the chat and the message box: inset from the column's edges so it reads as a card, a slab on its own tint with its title in the warn color. The chat moves up to make room for it, so the last lines of the reply stay in sight above it; nothing is painted over. The card never takes more than a third of the column, and a change longer than that scrolls inside it with `↑↓` or the mouse wheel. It is announced where you are looking: the row under the model says `waiting for you · allow?`, the header's state word is in the warn color, and the foot line shows the card's keys in the warn color. `[ui] bell = true`, or *bell on a question* in `/settings`, rings the terminal's bell once when a card opens; it is off by default. The card has these rows:
- **what** the call does (`edit stats.js`, `run cargo test`);
- **why**: the model's own words just before it asked;
- **risk** in plain words, including whether `/undo` can put it back;
- **the change**: the diff for an edit, or the command.

Every question Ryter asks takes the same keys: `Enter` is yes, `Shift+Enter` is yes and don't ask again where that answer exists, and `n` is no. A card can open while you are typing: a key that comes amid typing (within half a second of the last) goes on the prompt and answers nothing, Enter included, and so does a character that is none of the card's answers. Once you stop and look, the card's keys answer it. The keys are on the card's last row:
- **`⏎`** allows this call. An Enter pressed in the first half-second after the card opens is ignored, since it may have been meant to send a message, and so is an Enter still held down from then: the card answers to a press, not to a key that was down as it opened.
- **`⇧⏎`** (Shift+Enter) allows the kind of action the card names for the rest of the session: "edits to files in the project", or "`cargo test` commands". Anything else still asks. A terminal that sends a shifted Enter as a plain one allows once instead; `a` gives the same answer on any terminal.
- **`r`** on a bash ask opens `/permissions` with that command as a draft, so you can save a durable allow without yolo. The card stays until you answer. Outside-project writes, the project's `.env`, and root do not offer `r`.
- **`n`** denies, then asks **why?** on a line of its own (`Enter to skip`). Type a reason and press `Enter`: the model is told `the user said no: <your reason>`, word for word, followed by what a plain no tells it (not to retry it, and so on). `Enter` on the empty line, or `Esc`, sends a plain no, which reads as it always has. Once `n` is pressed nothing on that line can turn it into a yes. **`Esc`** on the card itself denies at once, with no reason.
- **Commands that delete, move, or discard files** (`rm`, `mv`, `git reset --hard`, `git clean`, deleting a branch) **writes outside the project that ask** (see "Outside the project") and **a command as root** (see "As root") are asked every time: `Enter` allows once, and there is no answer for the session.

If nobody answers for five minutes, the call ends with **timed out waiting for user — not a denial**. That is not the same as pressing `n`: the model is told silence is not a no. `ask_user` questions and the first-run “trust this project?” prompt are modals with a heavy top border. `^c` on a prompt while a turn runs stops the turn.

**Pickers.** In `/models` and `/help`, typing filters the list from a search row at the top of the panel. The model picker opens on the model you're using. On OpenRouter it lists only the models your account can use, with tool support: models your privacy settings (such as zero data retention), provider rules, or guardrails leave with no provider are left out. Change those at [openrouter.ai/settings/privacy](https://openrouter.ai/settings/privacy), and the list follows the next time it refreshes. Model lists also leave out what can't hold a conversation in a terminal: batch routes (`:batch`, which answer hours later without streaming) and models that make images or audio. A model id you type into `config.toml` or `--model` is used as given.

**When a turn stops by itself**, the chat says why:
- the model made the same call and got the same result five times (it is told at the third);
- it used the rounds one message may have: 150 unless *rounds a turn* in `/settings`, `[limits] rounds` in `config.toml`, or `--rounds N` for one run says otherwise, and `0` lifts the cap (say “continue”); or, in build mode, the project's check still failed after the three extra rounds *done means checked* gives it (*check rounds* in `/settings`, Settings → Session in the window, `[limits] check_rounds`);
- the provider sent nothing but keep-alives for 5 minutes (15 for a local server), or reported an error mid-reply;
- a reply was cut off at the output limit three times in a row.

### Keys

`/help` (or `F1`) lists every binding, filterable by typing. The essentials:

| Key | Does |
| --- | --- |
| `Enter` / `Shift+Enter` | send (while a turn runs: steer it) / newline |
| `Ctrl+N` | while a turn runs: send when it is done (queued) |
| `↑` | on an empty prompt with messages queued: the newest back into the prompt to edit; otherwise prompt history |
| `^v` / `Alt+V` | attach the clipboard's image; `Backspace` at the prompt's start takes the last chip off |
| `/` | command palette |
| `@` | the list of project files to name; `Tab` or `Enter` completes |
| `Esc` | back one level: close panel → close palette or file list → drop the newest queued message → cancel turn → clear the prompt; twice on an empty prompt with no turn running: `/rewind` |
| `^c` | clear composer → cancel turn → quit (press twice within 2 s) |
| `^d` | quit when the composer is empty |
| `^r` | toggle the reasoning pane |
| `^b` | show or hide the rail (`F2` does the same) |
| `^o` | show every edit and finished turn whole, or folded |
| `$` | the spend drawer, when the composer is empty |
| `^l` | redraw |
| `PgUp` / `PgDn` | scroll the transcript one viewport |
| `Shift+↑` / `Shift+↓` | scroll one row |
| `Ctrl+Home` / `Ctrl+End` | top / bottom (re-engages follow) |
| `Ctrl+↑` / `Ctrl+↓` | previous / next turn |
| `Alt+↑` / `Alt+↓` | pick an edit row in the conversation (marked `▶─`), newer to older; `Esc` lets go |
| `Alt+E` | open the picked edit's file (the newest edit's when none is picked) in your editor at its first changed line |
| `F1` | `/help` |

Inside a panel: `↑↓` move, `PgUp`/`PgDn` page, `Enter` activate, `Tab` next field, `Space` or `←→` change a toggle/select, `Esc` back. `Esc` on a form with changes (`/settings`) asks whether to save them; `^s` still saves at once. Each panel’s legend line names its own extra keys (`t` test a connection, `d` remove, `c` compact, and so on). Wherever a panel asks before removing something (a connection, an MCP server, a skill, a hook, a rule, a session), the question is the same: `Enter` removes, `n` keeps.

Mouse: wheel scrolls the chat, clicking a card opens its panel, clicking the status row under the model, or the reasoning pane's header, toggles the pane.

**Links.** A link in a reply, and a web address (`http://` or `https://`) in a tool's output or a notice, is an OSC 8 hyperlink: in a terminal that supports them (kitty, WezTerm, iTerm2, GNOME Terminal and other VTE terminals, Konsole, foot, Windows Terminal, Ghostty, and `tmux` 3.4+ with `set -as terminal-features ",*:hyperlinks"`), a click opens it. While Ryter has the mouse, most terminals want a modifier held for that (`Shift`, or `Ctrl`, as yours has it), or release the mouse with `^g`. An address that wraps opens whole from any of its rows. A terminal without them shows the same text and nothing else. Other kinds of address (`file:`, `javascript:`) stay plain text.

**Opening a file in your editor.** `Alt+↑` picks the newest edit row in the conversation (a write or an edit, marked `▶─`), again the one before it, `Alt+↓` the one after; `Alt+E` opens that file in `$VISUAL` (or `$EDITOR`, or `vi`) at the edit's first changed line, and Ryter's screen comes back when the editor exits. The line goes in the form the editor reads: `+LINE file` for vi, Vim, Neovim, Emacs, nano, micro and kak; `-g file:LINE` for VS Code and its forks; `file:LINE` for Sublime Text, Zed and Helix; `-l LINE file` for Kate. Any other editor gets the file alone, at its top. In `/changes`, `e` does the same for the selected file at the selected change; paths there run from the repository's top folder, so started in a subfolder, a change outside that subfolder is outside the project and is not opened. A file outside the project, or one Ryter holds secret (`.env`, keys, credentials), is not opened, and the chat says why. Edits in a folded turn can't be picked until `^o` shows it whole.

**A side question (`/btw`).** `/btw <question>` asks something beside the conversation, without putting it in: "what was the name of that flag?", "which file had the parser?". It goes, with the conversation as it stands, to the model of the mode you are in, its own model where it has one, otherwise the one every mode uses, and never another (not the scout's). It may read (`read_file`, `list_dir`, `grep`, `glob`, under the plan mode's gate) and nothing else: any other tool it calls is refused, and it takes at most four rounds. The answer shows on a card of its own, with the mode, the model and what it cost under it (`plan · claude-opus-5.5 · $0.004 · not in the conversation`); `Esc` closes it, and closing it while the question is still out stops it. Neither the question nor the answer enters the conversation or is saved with the session, so the model never sees them later; what it cost is on `/spend`, on the asking mode's rows. It is sent with the conversation's own prompt and tools, so the provider's cache serves most of it. `/btw` is asked between turns: while a turn runs it says so and sends nothing, since a message typed then steers the turn. In the window, *btw* in the command palette (`Ctrl+K`), or `/btw <question>` in the message box, opens a popover with the question field and the answer.

**Copying a reply.** `/copy` puts the model's last reply on the clipboard as it wrote it (markdown and all), `/copy 2` the one before it, and so on; the chat says which and how many lines (`copied the last reply · 12 lines`). It goes the same way a selection does (below).

**Selecting text.** Hold the left button and drag: what you drag over is highlighted, and letting go copies it to the clipboard. The last row says so for a moment (`copied 9 lines`). A click without a drag copies nothing, and does what a click did: it acts when you let go, in the cell you pressed, since a press may be the start of a drag.

- **In the conversation** the selection is the text, not the screen: the timeline beside it is never in it, and the highlight stays on the words while a reply streams in or the pane scrolls. Hold the pointer above or below the pane with the button down and it scrolls that way and selects on, so more than a screenful can be copied.
- **A code block is copied as code:** without the box drawn around it or its line numbers, and with every space of its own, so the body of a function keeps its indentation.
- **What is drawn over the conversation is selected as itself:** the question pinned at the top while you are scrolled up, and the command palette. A drag from the text onto either stops at the last row of text in sight and scrolls toward it, as at the pane's edge. What is highlighted is what is copied.
- **`Alt` held while dragging** selects a rectangle instead of lines.
- **Elsewhere** (the message box, a card on the right, anything on the screen while a panel is open) the selection is the cells you drag over, kept to the part of the screen it began in. A panel that opens over the conversation while you are dragging ends the selection.
- **Where the copy goes:** your terminal is asked to put it on the clipboard (OSC 52, which also works over `ssh`), and your desktop's own tool is run as well when one is installed: `wl-copy` on Wayland, `xclip` or `xsel` on X11, `pbcopy` on a Mac. A terminal that ignores OSC 52 on a machine with none of those tools leaves the clipboard as it was; inside `tmux`, OSC 52 needs `set -g set-clipboard on`.
- **Lines that wrapped on the screen are copied as the rows you saw,** one line each.
- **Your terminal's own selection** is still there with its modifier (Shift+drag on most), and `[ui] mouse = false` turns capture off entirely.

Without a tty, use headless:

```sh
ryter -p "add a --json flag" --always-approve
ryter -p "…" --json                  # NDJSON AgentEvent stream, then a result record
ryter -c -p "continue"               # continue the latest session
ryter -p "and the tests" --resume 3f9c2a1b   # continue that session (this directory's)
git diff | ryter -p - --mode plan    # the prompt from stdin
git diff | ryter -p "review this"    # a prompt, with what is piped as context
ryter -p "…" --no-stdin              # leave stdin unread
ryter --prompt-file task.md          # the prompt from a file
ryter -p "…" --deny "git push*" --deny "curl *"   # refused for this run only
ryter -p "…" --output-schema verdict.json         # the answer as JSON of that shape
```

`--always-approve` treats Ask as Allow, except a write outside the project, scratch space and your home folder, which headless refuses. `--yolo` says yes to those too. Deny still wins, in both.

**For scripts.** What a headless run did is in its [exit code](#exit-codes): 0 completed, 1 an error, 4 the round cap, 5 stuck, 6 cut off, 7 cancelled, 8 something needed a person's yes, 9 the answer did not match its schema. Ctrl+C (or `kill -INT`) stops the turn as Esc does in the TUI, and the run ends with 7; a second Ctrl+C quits at once. Without `--json`, a run that did not complete says why on stderr, with its code.

- **`--json`** prints one JSON object a line: the events `events.jsonl` holds, each with `"schema": 1` at its end, then a closing `result` record:

  ```json
  {"kind":"result","schema":1,"result":{"reason":"completed","exit_code":0,"text":"…","session":"3f9c2a1b…","spend":{"usd":0.012,"session_usd":0.034,"unknown":false},"files_changed":["src/main.rs"],"check":"passed","unanswered":[]}}
  ```

  `reason` is `completed`, `round_cap`, `stuck`, `cut_off`, `cancelled`, `refused`, `schema_mismatch` or `error`, and `exit_code` the code the run ends with. `text` is the model's final answer. `spend.usd` is what this run's calls cost, `session_usd` the session's total with earlier runs of it, and `unknown` says a call could not be priced, so both are a lower bound. `files_changed` lists the project's files Ryter's edits changed (a file a shell command changed is not in it). `check` is how the project's check (or a whole run of its tests) came out this run: `passed`, `failed`, or `null` when none ran. `unanswered` names each call that needed a person's yes. An `error` record also has `error`, the message, and `session` is `null` when the run failed before it had one. `jq -r 'select(.kind=="result") | .result.reason'` reads the reason. A change to these fields is an addition; one that is not raises `schema`.
- **The prompt.** `-p -` reads it from stdin, and `--prompt-file <path>` from a file (not both). With a prompt given either of those other ways, what is piped into stdin goes after it as a block of its own, headed `[Piped input: …]`, so `git diff | ryter -p "review this"` sends the diff with the request. Up to 1 MB of each; past that, point the model at a file instead. Stdin is read only when it is a pipe or a file: a terminal, `/dev/null` or a socket is left alone. A pipe is read to its end, or until it has stayed open with nothing new on it for 10 seconds: then the run goes on with what came, and says so on stderr. So a caller that hands Ryter a pipe and never closes it (`subprocess.Popen(…, stdin=PIPE)`) waits 10 seconds, not forever, and a command that is slow to print (`cargo test 2>&1 | ryter -p "why does this fail"`) is better written to a file first. `--no-stdin` leaves stdin unread, with no wait. `-p -` asked for stdin, so it reads to the end however long that takes. In a loop that reads its own input (`… | while read f; do ryter -p "fix $f"; done`), give each run `</dev/null` or `--no-stdin`, or the first run takes the rest of the list.
- **`--resume <id>`** continues that session (its id, or a unique start of it, as `ryter sessions` lists them) headless, in the mode it was left in unless `--mode` says otherwise. It must be one of this directory's sessions; one from another directory is refused before anything is sent. Each run's `result` record names its session, so a script can chain them: `id=$(ryter -p "plan it" --json | jq -r 'select(.kind=="result") | .result.session')`, then `ryter -p "now build it" --resume "$id" --mode build`. `-c` still continues the latest.
- **`--deny <pattern>`** (repeat it for more) refuses what the pattern matches, for this run only, in every mode: a command pattern as `[permissions.bash]` takes it (`*` any run of characters, `?` one, matched against each command of a line: `"git push*"`), or `edit` for the project's files. A pattern names a command, not one way of writing it: it is matched against the command as written, with its spaces as one, and as it runs behind wrappers and options, so `"git push*"` also refuses `timeout 60 git push`, `env git push`, `/usr/bin/git push`, `git -C . push` and the `git push` in a loop's body. `edit` refuses every edit Ryter's tools would make in the project, in every mode, the memory files (`ROADMAP.md`, `DECISIONS.md`, `notes/`) included; a shell command that writes a file is a command, so refuse it by its pattern. It only narrows: it wins over a more specific allow in your rules, over `--always-approve` and over `--yolo`, and nothing is saved. There is no `--allow`: a write outside the project, the project's `.env` and root are never opened from the command line. `--deny` covers the model's shell commands and edits; the commands of the run file (`.ryter/run.toml`) are yours and run as they are.
- **`--output-schema <file.json>`** asks for the final answer as one JSON value matching that JSON Schema; the schema goes to the model with the prompt. The answer (the whole reply, or one fenced block) is checked: a mismatch is told to the model once, with what is wrong, and it answers again; still wrong, the run exits 9 and the record's `error` says what failed. A match is in the record as `output`. Ryter checks `type`, `properties`, `required`, `additionalProperties`, `items`, `enum`, `const`, the number, length and count bounds (`minimum`, `maxLength`, `minItems`, `uniqueItems` and the like), `pattern`, `anyOf`, `oneOf`, `allOf` and `not`, and passes over notes such as `title`, `description` and `format`. A schema with anything else (`$ref`, `if`, `patternProperties`) is refused before anything is sent, so no answer passes on a rule that wasn't checked.

Outbound MCP servers are not started in a headless run; they wait for the gate to judge MCP calls (0.80.0).

## Modes

One model works in your project, in auto to start with. There are two modes, **plan** and **build**, and a third choice, **auto**, that goes between them on its own. `Tab` goes plan, build, auto and back to plan, so from auto it is plan, then build, then auto again (`Shift+Tab`, which went between two rows of modes until the audit and scribe modes were removed in 0.56.2, does the same). `/plan`, `/build` and `/auto` jump straight to one. The sidebar's ledger, the prompt's chip and its rule all show the mode in its own color. To have the work checked or documented, ask for it in build mode: it runs the project's tests and the product, and writes documents as readily as code.

**Auto mode.** In auto, Ryter does what you would do between plan and build. Each message starts in plan. A small change it takes straight to build; for more it presents a plan, which is taken without a question, saved as an approved plan is (`.ryter/plan.md`), and its steps become the model's todo list. Then it works in build, a step at a time, and goes back to plan if it finds the plan wrong. The prompt's chip says `Auto · Plan` or `Auto · Build`, the chat says when it moves, and the rail's `Auto` row is marked. The gate is unchanged: a question still waits for you, and `/yolo` answers it.

There is no round cap in auto: the `rounds` a message may use (`/settings`, `[limits] rounds`, `--rounds`) holds in plan and build only. Instead the model is made to decide:

- **A todo list by the third round.** A message that goes three rounds in a row with no list (none written, none from a plan) and no file changed gets a line from Ryter: write the steps, or finish and say what you found or what is in the way. Two more such rounds and the turn stops, saying why. A round that changes files starts the count again: a change of a few lines is made without a list, as the mode's own note tells the model, and finding how to test it and running the tests take rounds of their own. Edits don't go on for ever without a list, though: twelve rounds of any work with no list bring the same line, and two more stop the turn, so a model going round a failing test without one is stopped.
- **A list that moves.** Eight rounds with no step closed, added or split get the same line; two more without a change stop the turn.
- **Done is the list done.** A model that stops with steps still open is told which and asked to go on; stopping again with the list as it was ends the turn, and the chat says how many steps are open. A line starting `Blocked:` ends it at once. In build, the project's check after edits still has to pass.

`Esc` stops it any time. `Tab` leaves auto for plan; `/plan` or `/build` leave it for that mode. A session left in auto opens in auto, and `/new` keeps it. Headless: `ryter -p --mode auto` plans and builds the same way, with nobody asked about the plan.

**Switching while a mode works.** A switch during a turn (`Tab`, `/plan`, `/build`) chooses the mode for your next message and nothing else: the mode that started the turn finishes it, on its own model. The prompt's chip and the sidebar's mark move to the mode you chose at once; the spinner stays on the mode working, and the `now` block, the status row and the name over the reply stay its model's. When the turn ends the switch lands. A message you send meanwhile steers the mode working; one you hold with `Ctrl+N` goes to the new mode. Two modes working at once is not something Ryter does.

**The mode a session starts in** is `[ui] start_in`, also *start in* at the top of `/settings` and in the window's Settings: `auto` (the default: plans and builds on its own), `plan` (read and propose first), `build` (straight to work), or `last` (the mode this project's most recent session ended in; plan when there is none). A value that is none of these is said at startup and starts in plan. A resumed session opens in the mode it was left in; one left in the audit or scribe mode, or a setting that names one, opens in plan. `ryter --mode build` opens in that mode for one run, whatever the setting. Before 0.61.2 the key was `start_mode` (and `start_hat` before 0.47); both still load. Every save of `~/.ryter/settings.toml` until then wrote `plan` there whether or not anybody chose it, and so did the example Ryter wrote to `~/.ryter/config.toml` on its first start (the line with the example's comment, `# the mode a new session opens in`). Those read as auto, and the first session that opens in auto because of one says so in one line, once. Choose plan again and it is saved as `start_in` and kept. A `plan` you typed yourself into a `config.toml` is kept as plan, and so is any start mode a trusted project's `.ryter/config.toml` chooses. `/new` keeps the mode you are in. Headless runs (`ryter -p`) are not affected: they are in build mode unless `--mode` says otherwise. A switch applies to your next message. The model can also offer a switch itself: from plan to build, say, it asks with a yes/no prompt, and on `Enter` it carries on in the new mode in the same turn. A plan has its own panel, below.

| Mode | May | May not |
| --- | --- | --- |
| **build** | edit files and run commands. Edits, your toolchains, scripts, inline code, the project's containers and ordinary git run without asking; what deletes, throws work away in git, publishes or leaves the machine asks (see "What asks"), and a command as root (`sudo <command>`) asks and then takes your password (see "As root"). Send questions to the scout | read secrets, run a shell handed a command as text, gain privilege without your yes and your password |
| **plan** | read, search, run read-only commands, look at the running product (a `GET` of its address, a screenshot of its page with `view_page`, a project program's `--help` or `--version`, a terminal product's screen with `view_terminal_app`), ask `check_package` what a dependency's latest release is and what is known against it, search the web through your provider (`web_search`, `web_fetch`), send a question to the scout, and show you a plan to approve | edit source, run anything that changes the project |

**A model for each mode.** A mode is what Ryter called a hat until 0.47. The old names still load wherever you may have written or saved them: `--hat`, `[hats.*]` in `config.toml`, `~/.ryter/hats.toml` (read until a `modes.toml` is saved beside it, and never removed), `[ui] start_hat`, and the `hat` field a hook is given. Every mode runs on one model until you give a mode its own. `/models` lists the seats on the left: *All modes*, then *Plan* and *Build*, each showing its model or "follows all modes". A model saved for the audit or scribe mode before 0.56.2 loads and is left out. Every seat lists the models of every connection you have a key for, each row saying which connection it is on. Pick a seat, pick a model, `⏎`, and the cursor moves to the next seat, so one visit sets them all. A model chosen for *All modes* from another connection moves the session to that connection, and the chat line says so ("model · claude-opus-5.5 · using anthropic"). To put one mode back, choose `default` at the top of its list. To put them all back, choose a model for *All modes*: that model is every mode's, a mode that had its own follows it again, and the chat says which did ("model · grok-4.7 · all modes follow it (plan had a model of its own)"). So set *All modes* first and then the modes that should differ. `/model <id>` typed by hand sets the shared model on the current connection; to change connection, pick that connection's row in `/models` or use `/provider`. The shared model is `[model]` in `config.toml` (`[orchestrator]` still loads); a mode's own choice is kept in `~/.ryter/modes.toml`, or as `[modes.<mode>]` in `config.toml` (`[specialists.*]` still loads).

- **Where it shows:** the rail's mode rows name each mode's model (or the status line on a narrow screen names the one working), and between turns your next message goes to the current mode's; `/models` names each mode's.
- **What a switch costs:** the modes share one conversation. A model that hasn't read it yet reads all of it at the full price the first time, and Ryter says so in the chat as it happens: "plan mode · grok-4.7 re-reads 42k tokens"; what that cost is on `/spend`. Nothing stops; the line is there so it isn't a surprise. Going back to a model that has read the conversation costs the same again if its provider's cache has lapsed.
- **A use for it:** a strong model for the plan, and a cheaper one to build it.

**Reads run at once.** When a reply asks for several things that only look (`read_file`, `list_dir`, `grep`, `glob`, `web_fetch`, `web_search`, `check_package`) one after another, Ryter runs them together, up to eight at a time, and answers each in its place in the order asked: five files read in one reply cost about one read's wait, not five. Each goes through the gate and your hooks as it would alone, and only calls the gate allows as they stand join: one that would ask you, one the gate refuses, and anything that changes or runs something waits its turn, so a read after an edit in the same reply sees the edit, and no two questions are on the screen at once. The prompt tells the model to ask for what it needs to read in one reply.

**Searching without reading.** `grep` takes `context` (lines before and after each match, up to 20), or `before` and `after` on their own, so the model sees what is around a match without reading the file; `multiline`, for a pattern that spans lines (`.` takes in line ends, `^` and `$` match at each line; a match shows as the lines it covers); and `output`: `lines` (the matching lines, as before), `files` (the paths that match) or `count` (how many lines match in each file, and the total). Context lines are `path-N-text`, matches `path:N:text`, and groups that don't touch are split by `--`, as ripgrep prints them. Without these grep answers exactly as it did. `glob` leaves out what `.gitignore` names, as grep does (hidden files are in, ignored ones out, and a folder the pattern names outright, such as `target/*.so`, is looked in, as grep searches a folder given as its path); when only ignored files match, it says how many and, for one, which. The row names what was asked beyond the pattern, the same words in the TUI and the window: `search  TODO (±3 lines · file names)`, with `1 line before`, `4 lines after`, `multiline`, `counts` and `any case` as they apply.

**Several files in one read.** `read_file` takes `paths` as well as `path`: up to 16 files, each with its own `offset` and `limit`, answered in one result with each file under `==> its path <==`, in the order named. The files are read at once, each through the gate and your hooks exactly as a read of that file alone would go: a `PreToolUse` hook on `read_file` runs once per file and sees that file's `path`. A file the gate refuses (a secret) or one that is not there says so under its own header, and the rest are read; the call counts as failed only when every file did. The files share one answer's room, two single reads' worth (64 KB) split between them, so a long file comes back in part with the offset to read on from. The chat's row names the files, `read a.rs, b.rs and 3 more files`.

**The model's todo list.** On a task of several steps the model keeps its own list with `todo_write`: each step pending, in progress or done, the whole list sent each time it changes. The rail shows it as `Todo · 2 of 5`, the step in progress marked `▸` in the mode's colour, done steps ticked and dim, at most eight rows with the oldest done ones folded into `… 3 done`. Saving it puts no row in the chat. The list is kept with the session, so a resumed session shows it again, and when the conversation is compacted the model is given the list as it left it, so a long task does not lose its place. A new session starts with none. Any mode may keep one; the prompt tells the model to use it for work of three steps or more, to mark a step in progress as it starts and done as soon as it is.

**The scout.** The plan and build modes can send a question that takes reading several files (where something is defined and used, how a flow works, what a module does) to a scout: a fresh model with the read tools alone, `read_file`, `list_dir`, `grep` and `glob`, no shell. It reads under the asking mode's gate, so it is refused the same secrets, and answers with its conclusion and the paths and lines it rests on. Its reading stays out of the conversation: only the answer comes back, so the mode's own context does not fill with files it looked at once. Several scout calls in one reply go out together, four at a time, each answered in its place, so separate questions take about as long as the slowest of them. The chat shows one row for each question, `scout  <the question>`, and on it what the scout read (`✓ 3 reads · 1 search`); what it cost is on `/spend`, as the asking mode's. The scout is not a mode: nothing on the rail, nothing to switch to. It runs on the asking mode's model unless one is chosen for it (*scout* in `/settings`, where the model is picked from the models' list; the Scout group of Settings → Session in the window; or `[scout]` in `config.toml`, a connection and a model), which is where a cheap model earns its place; `rounds` (12) caps one question. When the cap stops it, the mode gets what the scout had and the reason; a failure of the scout's own request comes back the same way, and the mode's turn goes on. The scout's spend is on the asking mode's rows, while the context ring and the status strip's token count keep the mode's own.

**How a project runs: `.ryter/run.toml`.** The build mode can start the product, build it, run its tests, check, lint and format it and stop it through one file, with commands you approved once: the command that starts it, an address that answers once it is up, its build, test, check, lint and format commands, and the command that stops it. The model asks for it with `run_project`; the plan mode starts nothing. A test run comes back to the model as what failed: each failed test with its assertion and where, and the runner's totals, for cargo test, go test, pytest, unittest, jest, vitest and mocha; a run that passed is its totals line. The last sixty lines, which is what the model used to get, carried the names and the totals and not the assertion, and the model spent a round running one test again to read it. A runner Ryter does not recognise still comes back as its last lines. The same digest leads a failed `bash` test run whose output was too long to keep whole.

**Tests by name and by file: `test`.** The model runs the project's tests with the `test` tool, with the test commands from the run file. With no arguments it runs every test command whole; in build mode, when files were edited this session and the runner can be narrowed to them, their own tests run first and the whole suite follows only once those pass, so a failure shows up in seconds under the names the model just touched instead of at the end of a long run (the chat row names both commands). With `filter` it runs the tests whose name matches, and Ryter adds the runner's own flag (cargo test takes the name as a substring of the test's path; pytest `-k`; go test `-run`; jest, vitest and bun test `-t`; mocha `--grep`), through `npm test`, `uv run`, `python -m` and the like, so the model never writes a runner's flag or guesses its syntax. With `files` it runs the tests that cover those files: a file in a Cargo workspace as its package (`-p`, with `--workspace` dropped so it is heard), a Python or script source file as the test file named for its whole stem (`tests/test_mod.py` for `mod.py`, `button.component.spec.ts` for `button.component.ts`, the one beside the source first), a file jest runs through `--findRelatedTests`, a Go file as its directory in place of every package the command named. A test folder the command itself names gives way to the files' tests; a path or pattern in it that is not a folder, or a script that names paths of its own, cannot be narrowed by files and says so. What comes back is the same digest, under the command as it actually ran, a line for each file the run does not cover, and a last line saying the whole suite has not run; a name that matched nothing is said in so many words. A command Ryter can't narrow (`make test`, several commands in one) is listed as not run rather than run whole under a narrow name, and with nothing left to run the call fails and says what to do. A whole run is the project's check, which Ryter's notes and the done-means-checked rule read; a narrowed one is not. The chat shows each run as `test  cargo test -p ryter-core newest` with its totals.

**The project's verbs: `build`, `check`, `lint`, `format`.** The run file can also carry the project's build, lint and format commands (`build = "cargo build"`, `lint = "cargo clippy"`, `format = "cargo fmt"`), and the model runs each with the tool of that name, approved once like the rest. `build`, `check` and `lint` come back as the check's report: the errors as the compiler or linter printed them, capped at twenty, or one word (`built`, `passed`, `clean`). `format` runs the formatter over the project and comes back with the files it changed, read from the project itself before and after (by content, so a formatter that writes a file back as it was changed nothing), and those files count as the round's edits: the check runs after them and the session's notes carry them. All four are the build mode's. The chat shows each as its own row, `lint  cargo clippy  ✗ 3 errors`. A verb the run file has no command for says so and points at bash or at proposing the file again. With no run file at all, a verb does not send the model off to read the project and propose one: Ryter reads the project's manifests (`Cargo.toml`, `package.json` with its scripts and lockfile, `go.mod`, `pyproject.toml` and its tools, a `Makefile`'s targets at the top) and puts the commands it found on the same approval panel, with a note saying which files they came from. A yes saves them as the run file and the verb runs in the same call; a no leaves things as before. The product's own `start`, `ready` and `stop` are never guessed: a server is the model's to read and propose.

**A project of several parts.** Every manifest counts, at the top and up to three folders under it, so a Rust backend with a frontend in `web/` gets both. A nested part's commands run from its own folder (`cd web && npm test`), and narrowing follows the `cd`: `test` with a name or with files runs that folder's runner, on that folder's files. There is one `build`, one `check`, one `lint` and one `format` in a run file, so several parts share a line, `cargo build && (cd web && npm run build)`, and the first to fail stops the rest. Folders of fixtures, examples, benchmarks and tests are not parts, nor is what the ignore files hide. A Cargo workspace runs its members, read as cargo reads them: what `members` names, the workspace's own package, and their path dependencies (a path in `[workspace.dependencies]` once a member inherits it), less what `exclude` names; a package inside the workspace that is none of these stays a part, and cargo's own refusal of it is what you see. A Node workspace member with tests of its own is run by its root only when the root's `test` script hands the run on to every member (`--workspaces`, `pnpm -r`, `turbo`, `lerna run`, `nx run-many`, with no option but those known to leave the selection whole, such as `--parallel` or `--if-present`); otherwise it is a part with its own command, and if the root's runner also walks into it, it can run twice. A member with no tests of its own is left to its root. A `pyproject.toml` beside other manifests with no Python tests is taken for a linter's settings, not a suite: `python3 -m unittest` is proposed where it collects something (a `test*.py` beside the manifest or in a package), pytest where test files sit in a plain folder. What a command reaches is the folder it runs in, after `cd` and the program's own folder option (`npm --prefix web`, `pnpm --dir web`, `yarn --cwd web`, `go -C web`, `cargo --manifest-path web/Cargo.toml`); a word that only names a folder, or an option that picks some workspace packages (`npm -w`, `pnpm --filter`, `cargo -p`), is said to be unread. A Makefile is read only with no other manifest at the top. With neither, `test*.py` files that `unittest` collects at the top or in a package are a Python suite, `python3 -m unittest` (`pytest` beside a `conftest.py`), and the panel says the commands were read from the test*.py files. At most eight parts are proposed. Ryter never rewrites a run file you have: it reads your commands against the parts it finds and the panel says what they reach (`tests cover Cargo.toml and web/package.json`, `tests leave out e2e/package.json`), or that it can't tell, for a command it can't read, such as `make test`. A whole run of `test` names what it left out in the same way.

**The check after edits.** `check` in the run file is the project's fast check: `cargo check`, `tsc --noEmit`, `pyright`, `go vet`, whatever the project has. In build mode, after each round in which the model edited files, Ryter runs it itself and hands the model the errors (capped at 20, as the compiler printed them; a check that runs tests, its failed tests the same way) before its next round, so the model does not spend a round running the check and does not skip it. The chat shows the check as its own row, `check  cargo check`, with `✓` or `✗ 2 errors` and the errors under it. The check runs only from a run file you have approved as it stands: nothing is asked mid-round. It goes through your `PreToolUse`/`PostToolUse` hooks as `run_project`, like the model's own call. The model can also run it on request with `run_project` (action `check`).

**Done means checked.** In build mode, the model's "done" with the check still failing is not the end of the turn. Ryter puts the failures back to it (the chat says `not done: cargo check still fails · round 1 of 3`) and the model goes on; the turn ends when the check passes, or when the model says in a line starting `Blocked:` what is in the way, which the chat shows, or after three such rounds, when the chat says the check still fails and the turn ends on the model's last word. *Check rounds* in `/settings`, Settings → Session in the window, or `[limits] check_rounds` in `config.toml` sets how many (3; `0` turns it off, and the turn ends on the model's word as before); the chat's line when they run out says where. Only the run file's fast check is held to, not the test suite, and a check whose program is not on this machine is not held against the model. Nothing about the gate changes: what asked before still asks, and the round cap still stops the turn. Headless runs and the bench get the same loop.

```toml
start = "docker compose up -d --wait"
ready = "http://localhost:8000/healthz"
test  = [
    "docker compose run --rm web pytest -q",
    "docker compose run --rm web ruff check .",
]
stop  = "docker compose down"
```

- **The model drafts it, you approve it.** The first time a mode needs it, it reads the project and proposes the commands on a card under the conversation, where Ryter's questions are asked, with the reply still in view above it: `Enter` approves and saves the file, `e` says what to change, `n` rejects. Leave out what the project doesn't have.
- **You are shown every word.** A command longer than the panel wraps under itself, and `Enter` is taken only once the last row has been on screen: what you approve here runs without another question. A command that deletes or discards something is pointed out above the list.
- **Ryter runs what you approved, itself.** Starting waits for HTTP 200–399 from `ready`, for up to five minutes. HTTPS performs normal TLS certificate verification. A TCP connection or a 401/404 is not ready. If the address is already occupied, stop that service or choose another address before starting. A start command that stays in the foreground (`npm run dev`, `cargo run`) is kept running by Ryter; through the shell tool it would be cut off when the command didn't return.
- **Approval is of what you were shown.** Quoted spaces and line breaks in commands survive saving and reloading unchanged. Approval is kept in `~/.ryter/run-approved.toml`, not in the project. A run file that came with a clone, or that anyone changed since (you, the model, a `git pull`), is shown to you again before anything in it runs, and a file rewritten while you were reading is not the one you approved.
- **It is the project's own file, or it is not read.** Ryter writes the run file, and its plans, decisions and reports, into the project and never through a link: a project that arrives with a link where one of those files goes has the link replaced, not followed, and a link there is not read either.
- **Limits:** a command Ryter runs for nobody (`sudo`, inline code) can't be in it, and `ready` has to be an address on this machine. A `stop` of `pkill -f name` written out is refused with the fix: the pattern matches the shell that runs it.
- **Headless** (`ryter -p`), nobody can approve anything, so the model can't save a run file. One you wrote yourself runs with `--always-approve`, as far as that flag reaches in build mode: nothing outside the project, scratch space and your home folder. It is not recorded as approved, so the TUI still asks.
- **A start that doesn't come up is taken down again.** If startup exits with an error, `ready` never answers, or you press `esc`, Ryter runs the approved stop command and ends its owned process group. If cleanup or `/stop` fails, the record stays available for retry, including after resume. Retry `/stop` before starting it again.

**Seeing the product's page: `view_page`.** In plan mode the model can take a screenshot of a page of the running product and see it as an image: how it lays out and what it says. It is the product's own address only: the run file's `ready` address (its scheme, host and port), with a path the model chooses (`/settings`) or the `ready` address itself. Any other address in the call is refused. While the page loads, the browser is held to that same host and port: a redirect, a meta refresh, a script's navigation, or an image, script or stylesheet from anywhere else is sent to a proxy that doesn't exist and fails, so a page that loads from another host (a CDN's font, say) shows without it. The web tools' rules for the rest of the web are unchanged. The run file has to be one you approved as it stands, and the product has to be running (the build mode starts it with `run_project`).

- **Ryter ships no browser.** It runs a headless Chromium you already have: the first of `chromium`, `chromium-browser`, `google-chrome` and `google-chrome-stable` on your `PATH`, or the one you set in `/settings` → *tools* → *browser* (the window: Settings → Session → *Browser*), saved to `~/.ryter/settings.toml` as `[browser] path`. A project's own `.ryter/config.toml` can't set it. With none found, the model is told which to install and where the path is set, and says so.
- **You approve the browser once per project,** as you approve the run file: the first `view_page` asks, naming the browser's path (`view_page · run the browser /usr/bin/chromium`), and a yes is kept in `~/.ryter/browser-approved.toml`, outside the project. Another project, or another browser at another path, asks again. A no runs nothing and is not kept. Headless (`ryter -p`), nobody can approve it, so it runs only with `--always-approve` or `--yolo`, and that once is not recorded.
- **How it runs:** `--headless=new --disable-gpu --no-first-run --no-default-browser-check`, a fresh profile in a folder of its own under the temporary folder (removed after), `--screenshot`, `--window-size` from the call (1280×800 unless the model asks for another, 200 to 2560 a side), and `--proxy-server=http://ryter-view-page.invalid:9` with `--proxy-bypass-list=<host>:<port>;<-loopback>` (`<-loopback>` takes away Chromium's own exception for this machine, so another port here is held back too) and `--force-webrtc-ip-handling-policy=disable_non_proxied_udp`; the browser is run by the path it was found at, a link kept as a link (a snap's `/snap/bin/chromium` chooses the app by that name). Chromium's own sandbox is left as Chromium sets it. It has 30 seconds; `esc` ends it and everything it started.
- **The row** says what was shot, the same in both screens: `viewed  page http://127.0.0.1:8000/settings 1280×800`. The TUI puts the screenshot's tag under it, `[image: page 1280×800.png · 84 KB]`; the window shows the screenshot as a thumbnail there, which opens it whole.
- **A model that can't see images** gets a line in the screenshot's place, `[image omitted: page 1280×800.png, 84 KB]`, as for any tool's image.
- **Only the plan mode has it** (decision D6 is open), as with the web tools: the build mode is refused it and told to switch to plan.

**The product is left running.** After `run_project` starts it, the product stays up, so you can look at it yourself. The chat says where it is.

- **`/stop`** stops it: the `stop` command, or, when the file has none, ending the start command Ryter is holding. A `stop` of `pkill -f name` matches the shell that runs it and ends that too; Ryter counts that as the stop working, and the model is told to write the pattern as `[n]ame` when it proposes one. A `stop` corrected in the run file after a failed cleanup is the one the retry uses.
- **Quitting asks.** With the product still up, `^c` shows "stop the project?": `⏎` stops it and leaves, `n` leaves it running, `esc` stays.
- **A later session knows.** Left running, it is remembered: the next session in that project says so, `run_project` doesn't start it a second time, and `/stop` there runs the `stop` command. A start command left running with no `stop` command is yours to end; Ryter gives you its process number and doesn't end a process it can't be sure is the one it started.
- **Only what Ryter started.** It never stops containers or processes it didn't start, and never removes volumes unless your `stop` command says to.

**Seeing a terminal product: `view_terminal_app`.** For a product that runs in a terminal (a TUI or a CLI), the plan mode can look at its screen as you would. Ryter runs the run file's `start` command, the one you approved and nothing else, in a terminal of its own at the size asked for (80×24 by default, from 20×5 to 300×100, at most 8,000 cells in all, so a wide screen gets fewer rows: 26 at 300 columns, which keeps the whole screen inside what a tool result may hold), waits until nothing has been drawn for half a second, types the keys the model gave, waits again, and hands the model the screen as plain text with where the cursor is. Then it stops the program and everything it started. It is not a shell: the call takes no command, and with no approved run file it runs nothing and says so, asking you to approve a run file that came with the project as `run_project` would.

- **Keys.** Text is typed as it is. Keys go in braces: `{Enter}`, `{Tab}`, `{Shift+Tab}`, `{Esc}`, `{Backspace}`, `{Delete}`, `{Up}`, `{Down}`, `{Left}`, `{Right}`, `{Home}`, `{End}`, `{PageUp}`, `{PageDown}`, `{F1}` to `{F12}`, `{Ctrl+C}` (Ctrl and any letter), and `{wait 500}` to pause that many milliseconds (at most 10,000). `{{` types a brace. So `j{Down}{Enter}{wait 300}q` types j, moves down, presses Enter, waits, and types q.
- **Waiting.** `wait_for` holds the keys until the screen shows that text, for a product that builds before it draws (`cargo run`). `settle_ms` (100 to 10,000) is how long the screen must stay still, and `timeout_secs` (1 to 120, 30 by default) caps the whole view. A screen that never settles (a clock, a spinner) is read as it stood when the time ran out, and said so; a program that exits first is read as it left the screen, with its exit code.
- **Its row** reads `viewed  screen 80×24`, with `settled`, `still changing`, `not ready` (the `wait_for` text never showed) or `exited 1` beside it, the same in the TUI and the window. In the TUI the screen is drawn under the row, its first eight rows until `^O` shows it whole; in the window it is a monospace block under the row.
- **The plan mode's alone.** Like `web_fetch`, it is offered to every mode and the gate lets only the plan mode run it (decision D6 may give it to the build mode). The `start` command was checked as `bash` is when you approved the run file and is checked again each time.
- **What the keys do is not judged.** The gate checks the `start` command, not the keys: the program does whatever they tell it, and the plan mode takes no checkpoint, so `/undo` cannot take it back. A key that saves or deletes in your product, or a shell escape (`:!` in a vim-like editor, `!` in a pager or file manager), would act on the project, or beyond it with the sandbox off. The model is told to send only keys that look (move, open, switch, quit); choose the `workspace` sandbox profile in `/settings` if your product can reach a shell from a key (see "Sandbox profiles").
- **Not beside a running product.** While the product Ryter started (`run_project start`, or one an earlier session left running) is up, it refuses and runs nothing: a second copy would clash with the first on its port, or, for a foreground `docker compose up`, stopping the copy would stop the stack Ryter says is running. Stop it with `/stop` first.
- **A screen too large to send whole** (which the cell limit should prevent) has its last rows left out and the model told which, rather than being cut through its middle.

**Approving a plan.** When the model has a plan, it shows it in a panel instead of writing it into the chat: the goal, the steps, the files, the risks, and how to verify it. `↑`/`↓` and `PgUp`/`PgDn` scroll a long one. You answer:

- **`Enter` approves.** The plan is saved in the project as `.ryter/plan.md`, the fixed path every mode reads, and as `.ryter/plans/<date>-<title>.md`, the dated copy that stays when the next plan replaces it; Ryter switches to build mode, and the model builds from that file in the same turn. Earlier plans are kept beside it, and whether to commit them is yours to decide.
- **`e` adjusts.** Type what should change. The model revises the plan and shows it again. Nothing is saved yet.
- **`n` (or `Esc`) rejects.** Nothing is saved, and the mode stays as it was.

An `Enter` in the first half-second after the panel opens is ignored, as on every card, since it may have been meant to send a message. The panel waits as long as you take to read. A headless run (`ryter -p`) has nobody to approve a plan, so nothing is saved and the plan comes back as the answer.

**When the work differs from the plan, and the choices made in it.** An approved plan is not edited afterwards. Where the work comes to differ from it, the difference and its reason are recorded in `.ryter/decisions.md` in the project, under the plan they belong to. The choices made in the work go in the same file under `## work`: a library, a data model, a structure, a workaround, picked among others, and what you decided when the model asked, each with its reason (`- Chose: better-sqlite3 over an ORM` / `- Why: one file, synchronous, nothing to configure`). Every mode is shown the file's entries at the start of a session (the newest 6,000 characters when it has grown past that), so a later session or another mode builds on what was decided instead of deciding it again:

```
## plan: 2026-10-01-cms.md

### No export button in this pass
- Plan said: step 4, an Export button on the page list
- Built instead: no export
- Why: you said "skip the export button for now"
- Decided by: you · 2026-10-01 14:20
```

- **When an entry is added:** when you tell the model to leave out, add or change something the plan says, and when the model finds a step can't be done as written and takes another way to the same goal. Those are signed "build mode" with the model's name.
- **You see each one.** The chat says "decision recorded: No export button in this pass". Nothing stops and nothing is asked.
- **The file is yours.** Remove an entry you don't agree with, or add your own under the plan's heading. Whether to commit it is yours to decide, as with the plans.
- **Limits:** a difference from the plan needs a plan approved in this session; a choice in the work needs none. Either mode records one.

**What the chat shows.** The model narrates as it works: what it's doing next and why, each choice between approaches with its reason, and what it thinks went wrong when something fails. Each tool step shows what came of it, measured by Ryter: `new · 48 lines`, `rewrote · 76 lines (was 89)`, an edit's changed lines, `✓ 13 passed`, or `✗ exit 1` with the cause. Reads fold into one line, and a divider closes each turn that did work (`6 files (3 new, 3 changed, +153 −15) · 9 commands (9 ok) · 2:41`).

**What asks, in build mode.** The work runs: edits, your toolchains, scripts wherever they are, inline code (`python3 -c`, a heredoc to `node`), system programs (`mkdir`, `cp`, `mv`, `chmod`, `sed -i`), the project's containers, `git commit`, and a command Ryter has never heard of. A checkpoint before each build turn is what `/undo` comes back to. A question is kept for what no checkpoint undoes:

- **Deleting:** `rm`, `rmdir`, `truncate`, `find -delete`, `find -exec`, and the volumes of a stack (`docker compose down -v`, `docker volume rm`, any `prune`). Two exceptions, since a question would protect nothing: a file or folder of the command's own in scratch space (`rm -f /tmp/cookies.txt`; not `/tmp` itself, not `/tmp/*`, not a repository at, above, or nested below it, not a place this turn moved one of your files to), and a file this turn made (`write`, a redirect, `touch`, `cp`, `mkdir`), which the turn's checkpoint does not hold, so `cat > probe.sh; sh probe.sh; rm probe.sh` runs whole. The next turn's checkpoint holds the file, and deleting it then asks. A path with a space in it asks even in scratch space (`rm -f '/tmp/x y'`), since the gate cannot tell a quoted space from one the shell would split on.
- **Throwing work away in git:** `git reset --hard`, `git clean`, `git checkout -- <path>`, `git restore`, `git stash drop`, `git branch -D`.
- **Ending every `tmux` session:** `tmux kill-server`, and `tmux kill-session -a`. A `kill-session` of a session this turn started with `-s` runs; any other session asks. Ryter does not end sessions it did not start.
- **Leaving the machine:** `git push`, `cargo publish`, `npm publish`, `docker push`, a login; `curl` or `wget` sending a file or data to a host that isn't this machine, or a header, `-u`, user-agent, referer or `-w` value that expands a `$VAR` or looks like a secret to such a host; and a tool that works on a service somewhere else (`gh pr create`, `aws s3 sync`, `kubectl apply`, `terraform apply`, `fly deploy`, and their kind). Their looks run: `gh pr view`, `kubectl get`, `terraform plan`, and a download.
- **Writing anywhere but the project, scratch space or your home folder:** `/opt`, `/srv`, another disk, and a `cd` there followed by work. Those prompts say "outside the project" and offer `Enter` (allow once) or `n`.
- **The project's `.env`:** the build mode may write or copy one into being, asked every time (see "Safety").
- **As root:** `sudo <command>`, asked every time, and followed by sudo's own question for your password (see "As root").
- **A path only the shell can read:** `cat "$FILE"`, files handed over by `xargs`, a `cd "$DIR"` and everything after it. The gate can't see where it leads. `$PWD`, `$(pwd)` and `$HOME` it reads. What `curl` sends as text is not a path: a `$(date +%s)` inside a `-d` body or a `-F` field, a header, a `-w` format. `-d @file`, `-F name=@file`, `-T` and `-o` name files, and a variable in those is one the gate can't see.

Refused in every mode, whatever is answered: making something else of a variable (`${f%.txt}`, `${f:-x}`, `${f/a/b}`, `${f:1}`, `${!f}`), adding to one with `+=`, and copying one the same command set (`A=x; B=$A`), which can't be checked before they run, so write the value out; reading a secret or a credential folder (naming one is not reading it: `grep '\.env' .gitignore`, `sed -n '/\.pem/p' .gitignore` and `git check-ignore .env` run, `grep KEY .env` does not), `su`, `doas`, `pkexec` and every spelling of `sudo` but the plain one (see "As root"), a shell handed a command as text (`bash -c`, `sh <<<`, a pipe into `sh`), and rewiring the shell (`alias`, `HOME=`, `IFS=`, a coprocess, a nameref by `declare -n`). A variable that gives a program something else to load (`LD_PRELOAD`, `PATH=/tmp:$PATH`, `NODE_OPTIONS='--require …'`, `RUSTC_WRAPPER`, `DOCKER_HOST`) asks in build mode and is refused in the others. Ordinary variables run: `NODE_ENV=test`, `DATABASE_URL=…`, `RUST_BACKTRACE=1`, `PATH="$HOME/.cargo/bin:$PATH"`.

**Your own rules.** `/permissions` edits durable allow/ask/deny patterns without turning on yolo. Saves go to `~/.ryter/permissions.toml` (and apply to the running session). You can still hand-write `[permissions]` in `~/.ryter/config.toml`; once the TUI has saved, `permissions.toml` is the file that counts. A project's `.ryter/config.toml` can set its models, not what the gate asks about, so a repository can't widen the gate for itself. On an allow card for a bash ask, `r` opens the panel with that command as a draft (not for outside-project writes, the project's `.env`, or root).

```toml
[permissions]
edit = "allow"                      # or "ask": every edit of the project's files

[permissions.bash]
"rm -rf target" = "allow"           # a pattern over one command, as it runs
"rm -rf node_modules" = "allow"
"git push*" = "allow"
"docker compose down -v" = "allow"
"cargo publish*" = "deny"
"mv *" = "ask"
```

`*` is any run of characters and `?` one. A rule is matched against each command of a line (`cd src && mv a b` meets `"mv *"`), and the most specific pattern wins, the stricter answer at a tie. A rule can't open what the gate refuses: `"*" = "allow"` leaves `sudo` and reading secrets where they were. Root, `.env`, and outside-project writes still ask from the card when those prompts are what the gate raised.

**Three answers for the whole session.** `/tools` shows them. The *tools* row of `/settings` sets the running session's answer too, and is the one the next TUI session starts with; `--always-approve` and `--yolo` win over it, and headless takes its answer from the flags only:

- **ask** (the default): the questions above are asked.
- **always** (`/tools always`, `--always-approve`): every question is answered yes in advance, except a write outside the project, scratch space and your home folder, the project's `.env`, and a command as root, which still ask. Headless, those are refused.
- **yolo** (`/yolo`, `/tools yolo`, `--yolo`): every question is yes, those two included: the model writes anywhere it can reach, deletes, pushes, and makes a `.env`, without a word. A command as root is the one question it does not answer: the card still comes up, and then your password. What is refused stays refused: it still can't read your keys. Choose this on a machine you'd be fine wiping, with a sandbox profile that fits.

A toolchain runs the project's code: `cargo build` runs its build script and `npm install` its install scripts. Inline code and a script in `/tmp` can say anything a script of the project's can. If you don't want that unasked, a sandbox profile limits what any command can touch (see "Sandbox profiles"): with the questions this few, the profile is the boundary, not the prompt.

**Docker or Podman.** When both are installed the model is told to use Docker, unless you ask for Podman. With one installed it is told which.

**How a command is read.** The gate judges what will run, not what was written. Before it decides, it does what the shell would do:

- **Patterns and lists are expanded,** and every file they match is judged: `cat .en?` is `cat .env`, and `cat ~/.s?h/id_rsa` is the key. A pattern in quotes is a pattern for the program (`find -name '*.py'`), and is left alone.
- **A `cd` moves where the rest is judged from.** `cd app && npm test` is judged in `app/`. Where a `cd` may not have run (after `||`, in a subshell, under `if`), the rest is judged from both places.
- **An option's value is a path like any other:** `--file=.env` and `-f.env` get the answer `.env` gets.
- **The shell's own words are not the program:** in `if …; then make; fi` the command is `make`.
- **A redirect is read wherever it is written** (`echo x>file`), and a backslash at the end of a line joins it to the next.
- **A link is judged by what it points at,** whatever the link is called.

- **A here-document is what the command reads,** not commands: the lines between `<<EOF` and `EOF` are skipped. `python3 - <<EOF` is inline code, judged as that.
- **A process substitution is a pipe:** in `diff <(git show HEAD:f) f` the inner command is judged on its own, and the pipe is nowhere on disk.
- **A shell function is the commands in it:** `add() { curl …; }; add a; add b` is judged by the `curl`. In plan mode a function is refused, since it makes a name mean other commands.
- **`cd -` goes back** to where the last `cd` of the same command left, and stays put when there was none: commands start without an `OLDPWD`.

What the shell is told to read another way, the gate can't read at all, and refuses in every mode: setting `HOME`, `IFS`, `CDPATH`, `GLOBIGNORE` or `BASH_ENV`; `shopt`, `alias`, `hash`, `trap` and `enable`; a named coprocess; and `env -C`, which runs a command in another folder.

What the gate can read but not see through (a path built on a variable it doesn't know, like `$f/key` or `$f.txt`, files handed over by `xargs`) is a question in build mode and refused in plan. A bare `$f` it doesn't know is not read as a path: `cat $f` and `sed -i 's/a/b/' $f` pass, and the sandbox profile is what holds them. A variable set earlier in the same command to a plain value is read where it is used, whether set as `F=/tmp/x` or `export F=/tmp/x`, so `rm -f "$F"` after either is judged as `rm -f /tmp/x` is. A `for` loop's values listed in the same command are read the same way: `for f in index about; do sed -i 's/a/b/' $f.html; done` is judged once per value, as an edit of `index.html` and of `about.html`, and the strictest verdict holds; a pattern (`*.html`) or a `{a,b}` list in the head is read as if written where the name is used, and a substitution or another variable in it adds a part the gate can't read, without taking anything from the words around it; `for f; do` leaves the name unread. An element, `f[0]=x`, sets `$f`, and `${f}`, `"${f}"`, `${f[0]}` and `${f[@]}` all read it. Past that the gate reads no further: `${f#pre}`, `${f:-x}` and the rest of what bash can make of a name are refused, as are `f+=x`, `((i+=1))` with it, and a copy of a name the same command set; `((i++))` runs. A word that comes to nothing outside quotes is no word, so with `f` empty, `$f rm -rf /` is judged as `rm -rf /`. One that may come to nothing is judged both ways, pieces included: `{,sudo} id` is judged as `sudo id` too. A `{a,b}` list is written out first, as the shell writes it: `git {,push} x` is `git push x`, and a list of more than 256 words asks. A `git` verb the gate can't read (`git $v push`, `git $(x)`) is refused, as a program it can't read is, and the model is told to write the verb out; an argument it can't read asks where a flag would change the verdict (`git reset $x`, `git checkout $b`) and passes elsewhere (`git log $b`). `set -- …` is refused. Outside double quotes the shell expands what a name gives: `g='.en*'; cat $g` is judged as reading `.env`, and in `"$g"` it is text. `${…}` is one word whatever it holds, and nothing inside it ends a command. Where the gate can't say which value a name holds at a given moment, because it is set under a loop or a branch or something else can change it, every value the command gives it is judged and the strictest verdict holds, and a part that may be reading something the gate can't see is judged as unread too: `A=/etc/hosts; if x; then A=y; fi; cat $A` asks. A value with a space in it is judged both whole and split, as the shell splits an unquoted `$f`. Lists that multiply past 64 combinations are judged value by value, and ask. What `echo` and `printf` are given is text to them, not a file: `echo /etc/hosts` opens nothing and asks nothing. When a script of several commands asks, the card's title and its `what` row name the command that asked, and the body shows the whole script. "Allow all", `--always-approve` and `--yolo` answer that question yes in advance, as they do any other.

**As root.** A build sometimes needs what only root can do, most often a system package: the headers a crate links against, a database's client library. In build mode the model may run `sudo <command>`, and two things then happen on your screen, in this order:

1. **A card, "run as root".** It shows the whole command. `Enter` runs it, once; there is no "always", and `/tools always`, `--always-approve`, a rule in `[permissions]` and `/yolo` do not answer it for you. `n` or Esc refuses, and the model is told not to try again.
2. **sudo's question for your password**, in a panel of its own. What you type is shown as dots, held in that panel and handed to sudo: it is not in the composer, not in the conversation, not sent to the model, and not written to the session's log or to disk. Esc sends nothing, and sudo gives up.

By default the password is kept in memory for five minutes, so the next root command shows its card and then runs without asking again; `Tab` on the panel turns that off for a password you'd rather type each time. A password sudo turns down is dropped at once and asked for again, and the panel says so. Mind your system's limit on wrong tries (`pam_faillock` locks an account after a few).

How it works: a command Ryter runs has no terminal to prompt on, so for an approved root command Ryter puts its own `sudo` first on the command's `PATH` (`~/.ryter/bin/sudo`, which runs the real one with `-A`) and names `~/.ryter/bin/ryter-askpass` as the program sudo asks. That helper reaches the running Ryter over a socket only your account can open (`$XDG_RUNTIME_DIR/ryter/`), which answers only while a root command you approved is running. Nothing is installed outside `~/.ryter`, and Ryter itself never runs as root.

What it is held to:

- **One spelling, in a call of its own.** `sudo dnf install -y alsa-lib-devel`: the word `sudo`, then the program. Nothing comes before it on the line but a `cd` or another `sudo <command>`: a command that ran first could have made what the root command then names (`cargo build && sudo make install` is refused; `sudo make install && cargo build` and two separate calls are not). sudo's own options (`-n`, `-u`, `-E`, `-S`, `-i`, `-s`), a variable handed to it (`sudo X=1 make`), `sudo` behind another program (`env sudo`, `timeout 5 sudo`, `xargs sudo`), inside `$(…)`, a subshell, a function or an `if`, and a command only the shell can work out (`sudo "$CMD"`) are refused, and the refusal tells the model the spelling that works.
- **No refusal opens.** The command after `sudo` is judged as the build mode's own first, and what is refused there is refused as root: a shell handed its command as text (`sudo bash -c …`), the never-run list (`sudo systemctl …`, `sudo chown …`, `sudo mount …`), a secret, a system folder written by name (`sudo tee /etc/hosts`). A package manager writes `/usr` itself, which is what it is for; the gate reads the command, not what the program does.
- **Root is not handed what your account can't read.** What a command prints goes to the model, so a root command that names a file your account may not read (a pipe, a socket or a device as much as a file), reaches one through a link, or is run from inside a folder you can't enter (`cd /root && sudo ls`) is refused: `/etc/shadow`, `/etc/sudoers`, root's folder, another account's private files, a disk in `/dev`. So is one handed a folder that holds such a file at any depth, links followed: `sudo grep -r . .` over a project with a file you can't open, `sudo tar cf - /home`, `sudo cp -r /etc /tmp/x`. A listing that goes down the tree from above root's own folders is refused too, since it would print the names inside them: `sudo ls -R /etc`, `sudo find / -name id_rsa`, `sudo du -a /etc`. One level (`sudo ls -la /etc`) and a total (`sudo du -sh /var`) are still a question. A search that names no folder is searching the one it stands in. A folder of more than twenty thousand entries is refused rather than vouched for; name the files. Programs that only list or remove are not held to the folder rule (`ls`, `find`, `du`, `stat`, `rm`, `rmdir`), and what is removed is not read, so `sudo rm -rf pgdata` for a folder a container left behind is a question. Also refused: files the gate can't see before the command runs, which are a variable it doesn't know (`sudo cat $F`), `~name`, and files handed over by `xargs` or `find -exec`.
- **No program that runs a text of its own.** `sudo python3 x.py`, `sudo sh install.sh` and `sudo node -e …` are refused: an interpreter as root is a shell as root. So are their versioned names (`python3.12`, `perl5.36`), the shells in `busybox`, the system loader (`ld-linux…so`), `awk` and `sed`, editors, debuggers, and programs that exist to start another (`unshare`, `nsenter`, `script`), as the program or as a path among its arguments. A package named for one is a package: `sudo dnf install -y python3 gawk` asks.
- **What this does not promise.** The gate reads the command, by name and by what is on disk when it is judged. A program of the project's own runs (`sudo ./install.sh`, `sudo make install`), a package runs its scripts, and a program that is on no list can do as root what its options allow. The card shows you the whole command, and the yes and the password are yours: read it.
- **The build mode only.** Plan looks, and is told to say what is needed, and you switch to build.
- **Not headless, not in a run file, not under a sandbox profile.** With nobody at the screen there is nobody to ask. `.ryter/run.toml` holds commands that run without a question each time. And under `workspace` or `read-only`, the system itself stops `sudo` from gaining privilege; the model is told to name the command for you instead.
- **`su`, `doas` and `pkexec` are still never run.**

What root changes, `/undo` does not put back: the checkpoint holds the project's files. A cancelled turn (`Ctrl+C`) stops the command and closes the panel.

**Outside the project.** Scratch space (`/tmp`, `/var/tmp` and your system's temporary folder) is open to every mode, to read and to write, without a question. Your home folder, where tools keep their caches, configuration and builds, is open to every mode to read, and to build mode to write.

With these exceptions:

- **Never read or written:** credentials (`~/.ryter`, `~/.ssh`, `~/.gnupg`, `~/.aws`, `~/.docker`, `~/.config/gh`, and the like), your tools' saved logins (`~/.npmrc`, `~/.pypirc`, `~/.cargo/credentials.toml`, `~/.git-credentials`), your shell history, your browser's and mail client's folders, and secret files (`.env`, `*.pem`, `*.key`) wherever they are.
- **Never written:** shell startup files (`~/.bashrc`, `~/.zshrc`, `~/.profile`, …) and system folders (`/etc`, `/usr`, …).
- **What something runs later asks each time,** in build mode, and is refused in the others: a tool's own configuration in your home folder (`~/.gitconfig`, `~/.cargo/config.toml`, `~/.config/pip`, `~/.curlrc`), a folder of programs (`~/.local/bin`, `~/.cargo/bin`, any folder on your `PATH`), a program that is already there, and the files Python loads at every start. A line in one of those is a command the next `git status` or `cargo test` runs.
- **Another project:** a folder under your home that is a git repository other than this one can be read, but writing there asks each time in build mode and is refused in the others.
- **Deleting or moving** anything outside the project asks each time, scratch space and your home folder included.
- **Listing where the system keeps its programs and libraries** (`ls /usr/bin/python*`, `stat /usr/lib/…`, `readlink -f /usr/bin/python3`) runs without a question in build mode: it says what is installed and holds nobody's data. A path is judged by where it really leads, so a link out of those folders (Debian's `/usr/lib/ssl/certs` leads into `/etc`) asks, and so does a listing that walks down over `/usr/local/etc` or `/usr/local/share` (`ls -R /usr/local`, `du /usr`) or follows links as it goes (`-L`). Options count only written out in full: a shortened long option (`ls --recurs`) or one the rule doesn't know asks, and so does a lister behind a wrapper or an assignment (`env ls`, `LANG=C ls`). Reading a file there, and `/usr/local/etc`, `/usr/local/share` and `/etc`, still ask. The plan mode still refuses it as any read outside the project.

Anywhere else (`/opt`, `/srv`, another disk), the build mode asks each time and no other mode writes. Those prompts say "outside the project" and offer `Enter` (allow once) or `n`. "Allow all" and `--always-approve` don't cover them, so headless refuses them; `--yolo` does.

The plan mode changes nothing in the project and writes nothing in your home folder. What it may write is scratch space: a place to keep a test's output. Not a file a tool would read as configuration on its way up from the project: for a project kept in `/tmp`, that rules out a `conftest.py` or a `.cargo/config.toml` beside it, while `/tmp/out.txt` is fine.

**A sandbox profile is stricter than this for your home folder.** With `workspace` or `read-only` chosen in `/settings`, `/tmp` is open as it is here, but the system itself shuts your home folder (beyond your tools and their caches) to every command, whatever the rules above allow. The model is told so, so a refusal isn't reported as a broken tool. To have your home folder open to commands, the profile has to be `off`.

`xargs` in front of a command that prints files (`cat`, `grep`) is refused in plan mode: the files it is handed can't be checked, and a secret could be among them. Search with `grep -rn` or `rg` and a folder.

**Commands the gate refuses in every mode:**
- the never-run list (`su`, `ssh`, `dd`, `mkfs`, `systemctl`, `crontab`, …), however it's wrapped: `env -i su`, `nice dd`, `xargs ssh`, `busybox rm`. `sudo` is on it in every mode but build, and there in every spelling but `sudo <command>` (see "As root"): `env -i sudo`, `timeout 5 sudo`, `find -exec sudo` and `s\udo` are refused;
- a command whose name comes from a variable or `$(…)`, and `eval`;
- inline code for an interpreter, however the flag is spelled (`python -c`, `python3 -bc`, `node -pe`, `perl -E`, `php -r`, `bash -lc`), standard input, here-strings and heredocs: write it to a file and run the file;
- a tool handed a command as text: `make --eval`, `go test -exec`, `cargo --config`, `npm exec -c`, `python3 -m timeit`, `awk` calling `system()`;
- a secret handed to a program that isn't just looking at the file: `cp .env notes.txt`, `tar cf x.tar .env`, `source .env`, a copy or an archive of a folder that holds one, a variable set to it (`x=.env; cat $x`). `ls -l .env`, `test -f .env`, and a container's or `node`'s `--env-file` still run;
- a secret printed by any road: a pattern that matches it (`cat .en?`), an option's value (`diff --from-file=.env`), a link to it, a search through a folder that holds it (`grep -r KEY .`; name the folders, say which files with `--include`, or use `rg`, which leaves hidden and ignored files out), into a linked folder too where the search follows links (`grep -R`, `rg -L`), `git` (`git diff --no-index /dev/null .env`, `git show HEAD:.env`; and in a repository that tracks a secret, a `git` command that prints files has to say which: `git grep KEY -- src`, `git diff -- src`), or a command in one of the project's containers (`docker compose exec web cat /app/.env`);
- `git -c` settings that name a program (`alias.x=!cmd`, `core.sshCommand`, `core.pager`, …), `git --exec-path`, and `--upload-pack`.

`env` alone, which prints every variable, is not read-only. Commands run without Ryter's own API keys in their environment.

Every mode shares one system prompt (`prompts/solo.md`) and one tool list. The mode is a one-line note in front of each message, and the permission gate enforces it, so switching never throws away the provider's prompt cache.

Before each build turn changes anything, Ryter snapshots your files as a git object under `refs/ryter/undo/`, and again when the turn ends. Your branch, staging area, and files aren't touched. `/undo` puts back what the last build turn changed, and only that: the files it edited go back as they were, files it created are deleted, and anything you changed yourself since, in your editor or anywhere else, stays as you left it.

- **If you've since edited a file that turn changed,** `/undo` doesn't touch anything and names the file, since undoing would lose your edits. `/undo force` goes ahead anyway.
- **`/redo` reverses an undo,** forced or not, as long as no build turn has run since. If you've edited those files after the undo, it asks for `/redo force` the same way.
- **Gitignored files the model writes** (a local config, say) are saved before it writes them, so `/undo` puts them back too. Snapshots skip ignored files, and a command run through the shell isn't covered.

A folder that isn't a repository gets git set up before the first change, and Ryter says so: `git init` (your `init.defaultBranch`, else `main`), a `.gitignore` for secrets and caches unless one exists, and a first commit of what is already there. A repository with no commits gets just the first commit. It won't make one in your home folder, at the root, or in a folder that holds other projects' repositories (a folder like `~/workspace`). There, edits are made without snapshots, and `/undo` is unavailable. Where git is not installed at all (a fresh container, say), Ryter says that, not that the folder has no repository: `/undo`, `/changes` and `/storage` name the missing git, and the question card stops promising `/undo`.

### Rewind, fork and export

Your messages are the conversation's turns, numbered from 1 over the whole session: what Ryter says to the model itself, and a message you typed while a turn ran, are part of the turn they came in.

- **Rewind** goes back to the start of a turn: the conversation, the files, or both. The conversation is cut just before that turn's message, so every tool call before it keeps its answer, and what is cut is kept beside the transcript as `transcript.cut-1.jsonl` (then `-2`, and on), never deleted. The files are walked back with `/undo`, one build turn at a time, to the checkpoint taken in that turn or the first one after it; a turn that changed no files has nothing to take back. Your own edits since are safe as they are with `/undo`: the rewind names the files and changes nothing, files or conversation, until you rewind again with force, and `/redo` then brings the files back a build turn at a time. "Both" does the files first, so when they are refused, nothing changes.
- **Edit and resend** is a rewind to a turn with that turn's message back to edit; sending it runs the turn again from there. Images and files sent with the message are not brought back with it.
- **A rewind loses the prompt cache:** the provider held the conversation as it was, so the next message is read in full, at the full price.
- **Compacted turns** are listed greyed as "compacted": a compaction folded them into a summary, and only their words are left. Only the turns after the last compaction can be rewound to.
- **Fork** copies the session, up to a turn or whole, into a new session in the same project and goes on in it; the session it came from is not touched. The fork notes where it came from, and carries the spend rows of the session it came from, so its total says what the conversation so far cost; the project's total counts them once. A fork starts with no checkpoints: `/undo` and a rewind of files reach only what is done in it.
- **The checkpoint list** shows each checkpoint with the message of the turn it was taken in, its time and the files that turn changed, and the diff since it.
- **Export** writes a session out, locally: `md` is a readable transcript, `json` its raw messages. Tool output can hold secrets (a key a command printed), and Ryter does not redact it yet, so every export says so at the top: read it before you share it. From a screen it goes to `~/.ryter/exports/`, out of the project, readable by you alone. `ryter sessions export <id> [--format md|json] [-o file]` prints it, or writes it to the file (readable by you alone) with the warning on stderr.

**In the terminal:**
- **Rewind:** `Esc` twice within half a second, on an empty prompt with no turn running, or `/rewind`. The picker lists your turns newest first, a compacted one greyed and passed over; a turn that has "files changed since" beside it is one a rewind of files takes something back from. `Enter` on a turn shows the three choices, *Conversation and files*, *Conversation only* and *Files only* (`↑↓` and `Enter`, or `1` `2` `3`), under the prompt cache's warning; `Esc` goes back to the turns. Once the conversation is rewound, the chat is read again as it now stands and the turn's text is back in the prompt: edit it and press `Enter` to send it again. Refused over your edits, the picker names the files and asks: `Enter` rewinds anyway, `n` keeps them. `/rewind <turn> [both|conversation|files] [force]` does the same without the picker. An `Esc` that clears a draft, drops a queued message or stops a turn is not the first of the two, and any other key between them starts over.
- **Fork:** `/fork` forks the whole session, `/fork <turn>` what came before that turn; `f` in `/sessions`, then `Enter`, forks the session picked. The chat says what was forked into what, and that the fork has no checkpoints.
- **Export:** `/export` (markdown) or `/export json`, or `x` in `/sessions` then `m` or `j`. The chat says the file's path and the warning about secrets.
- **Checkpoints:** `/checkpoints` lists them, newest first: the turn, its message, when it was taken and how many files the turn changed. `Enter` opens `/changes` since that checkpoint. In `/changes`, `t` opens the same list to pick the base.

Checkpoints taken before 0.73.0 were not numbered by turn: where they stand in the way, a rewind of files says it can't match them to the turn, and `/undo` walks them back one turn at a time.

**In the window**, hovering one of your messages shows its turn's actions beside *Copy*:
- *Edit and resend* asks first, naming the prompt cache, then rewinds the conversation and the files to just before that message and puts its words back in the box: change them and send.
- *Rewind to here* asks which to take back: *Conversation and files*, *Conversation only* or *Files only*. Refused over your own edits, the line in the chat has *Force rewind*, which goes ahead as `/undo force` does.
- *Fork from here* opens a new session with the conversation before that message, and goes on in it; the session it came from stays as it is.

A message folded into a compaction shows "compacted" there instead, greyed, with no actions. *Commands* (`Ctrl+K`) has `rewind` too: every turn, newest first, the compacted ones greyed; pick one for the same three-way choice. A session's `⋯` menu on the left has *Fork* (the whole conversation) and *Export…* (Markdown or JSON, also `export` in *Commands*); the chat says where the file went, with *Copy* for its path, and the warning about secrets. The *Changes* sheet compares with the last build turn, the last commit, or *Since turn…*, the files as a turn of yours found them; its *Undo history* lists each checkpoint with its turn, what that turn asked, how many files it changed and when, and a click shows the diff since it, where a file or one change can be put back as from any other scope.

### Review and commit

**`/changes`** lists every changed file with its diff, taken apart change by change: each change of a file sits under a heading that says which it is and the lines it covers, numbered as the file is now, highlighted like the file. You can compare against either of two points:
- **Uncommitted** (the default): the last commit. This is what `/commit` would commit.
- **Last turn** (press `Tab`): the snapshot taken when the latest build turn started, so you see just what that turn did.
- **Since turn N** (press `t`, then pick a checkpoint): everything changed since that checkpoint, over all the turns after it. Once picked, `Tab` goes round all three.

Keys:
- `↑↓` picks a file, `←→` (or `[` `]`) picks one of its changes, and `PgUp`/`PgDn` scroll the diff.
- `x` drops the selected change alone: those lines go back to how they were at that point, and the file's other changes stay. It asks first: `Enter` drops it, `n` keeps it. A binary file, or one that is gone, has nothing to take apart, so `x` asks about the file.
- `X` puts the whole file back as it was at that point, deleting it if the file is new. The same question.
- `e` opens the selected file in `$VISUAL`/`$EDITOR` at the selected change's first line (see [Keys](#keys)); `r` reads the files again after.
- `c` opens `/commit`; `r` reads the files again.

Ryter snapshots first, so `/undo` brings a dropped change or a file back; with no model connected there is no snapshot, and the chat line says so. A link, or a file that is not text, has no lines to take apart either: `x` there asks about the file. The panel updates when a turn finishes. You can open it while a turn is running, but dropping a change, undoing a file and committing wait for the turn to finish.

**`/commit`** lists the uncommitted files, all ticked; `space` unticks one.
- **The message.** The model drafts it from the diff, your project's recent commit subjects (so it follows your style), and the conversation, including the model's narration of why. `e` edits it in the message box (`Shift+Enter` or `Alt+Enter` for a new line), and `d` drafts again. The draft is one small model call at low reasoning, and its cost shows in the spend card.
- **Committing.** `Enter` commits only the ticked files, with your git identity and your hooks. Anything you'd staged yourself stays staged and out of this commit. If a hook refuses, the panel shows why.
- **The receipt.** With receipts on (the default; `t` switches, and `[ui] receipts` remembers), the message ends with a trailer:

  ```
  Ryter: deepseek-pro-latest · $0.34 · tests ✓ 13 passed · review ✓ grok-4.7
  ```

  - **Model:** the models used since the previous commit.
  - **Cost:** what this project spent since the previous commit, across sessions, read from the spend logs. It shows `$0.34+ (some prices unknown)` when a call had no known price.
  - **Tests:** the latest test run's result. It says `tests not rerun after the last edit` if the model changed files after that run, or `no tests run`.

  `git log --grep "Ryter:"` finds them later.

Headless, `ryter -p` runs in build; `--mode plan` picks the other (`--hat` still works). Headless nobody can approve an edit, so pass `--always-approve` to let build change files.


**`/benchmark`** runs the bench's tasks on a model of your choice and tells you tasks solved per dollar, the number the README quotes. It runs on Linux only: the model's build mode runs under a process guard that needs a Linux child subreaper, and on macOS the command says so instead of running. The sandbox keeps the model from ending that guard; with the sandbox `off`, or on a kernel older than 6.12, the run says at its start that the guard could be lost, and a task that loses it is unscored and stops the run, with `ryter bench` ending what was left behind. The form takes the connection and the models (the build mode's, to start; Enter on the models row lists the connection's models with context and prices as `/models` shows them, typing filters, Enter adds or removes one, `⌫` on the row unpicks the last; models from several connections can sit together), the tasks (`standard`, the ten a current model solves; `hard`, thirteen that turn on rules a brief states and the visible tests leave alone, two of them with a test run that prints far past 32 KB and one that changes seven files; or `all`), the sandbox for the copies (`workspace`, or `off` where Landlock can't apply), and `runs of each`: 2, 3 or 5 runs every model that many times on the same tasks, a round of every model at a time, and the table gains a stability section (the tasks solved in each run, how many came out the same in every run and which did not, each run's median minutes), the same as `ryter bench --repeat N`. Enter on `start the run` begins it. Each task runs in a fresh copy of its project under the build mode, as its own `ryter` process, asking nobody anything; its hidden tests are copied in only afterwards and run in a bare environment under the same sandbox, so nothing in your shell can pass or fail a task for the model and nothing the model wrote can reach past the copy while they run. The run leaves your default connection and last model as they were. The panel shows the tasks ticking through with a result, a cost and a time each; `c` closes it while the run goes on, `Esc` asks before stopping after the task in progress; quitting Ryter stops the run the same way first and waits for it, so no paid build mode is left running. When the run is done the chat says how many were solved for how much, and the table is in `~/.ryter/bench/<date-time>-<model>/RESULTS.md`, beside `report.json` and each task's logs. With several models picked they run in turn, and the finish is a comparison: a line per model, most solved first and then the cheapest, with what each did not solve, so the cheapest model with a clean sheet is the one to seat for that work; the folder is `<date-time>-compare/` with a folder per model inside and the task-by-task table in its `RESULTS.md`. The same run is `ryter bench --level hard` from a shell, `-m` repeated to compare models (`-m openrouter=deepseek/deepseek-pro-latest` seats one on another connection; `ryter bench --list` names the tasks); Ctrl-C stops it after ending the task in progress, and the command exits 1 whenever the run did not go to its end: stopped, cancelled, or a report it could not write. The run spends real money on your key, with no cap: the level and the models you pick are what set its cost, and the panel shows it as it goes. A task whose toolchain is missing on the machine (`cargo`, `node`) is skipped and says so. Comparing other tools on the same tasks is `bench/compare.py` in the repository, which needs them installed. From 0.75.0 the tables also give each run's median time to first token and its tokens per second, measured as [the spend review](#spend) measures them, over every call of the run; `compare.py` gives them for Ryter's runs, the one tool whose events carry them, and a dash for the others. A call whose provider sent no usage counts as a call, but its estimated tokens are not added to the tables' token counts, which stay the providers' own.
## Choosing models

**Every model is chosen in `/models`.** The seats are on the left, each with the model it runs on now: *All modes*, then *Plan* and *Build*. The models for the chosen seat are on the right.
- **Choosing a seat:** `↑↓` picks one. `→` or `⏎` moves to its models, and typing starts a filter there straight away.
- **Setting a model:** `⏎` sets the highlighted model for the seat and takes you back to the seats, on the next one. On *All modes* it sets it for every mode, and the keys say so (`enter set for all modes`): modes that had their own model follow this one again, and if the row is on another connection the session moves there. You can set every seat in one visit: pick, `⏎`, pick, `⏎`. A `✓` marks each seat you've set.
- **Other keys:** `←` goes back to the seats without setting anything. `Tab` steps the highlighted model's reasoning, `s` sorts (relevance, name, context, price), and `Esc` closes.
- **A model the list doesn't have:** type its id in the filter (an OpenRouter `:nitro` variant, a model released since the list was fetched). When no listed model has that exact id, the last row offers `use model id <id> on <connection>`; `↓` to it and `⏎` sets it for the seat, on the seat's connection. The window's model chip has the same row, *Use model id…*, for every mode; for one mode, the window's Settings > Models has *Use a model id for*, with the mode, the connection and the id.

When you choose a model in `/models`, in the window's model chip, or in the window's Settings, Ryter sends one tiny request with a tool to check it, on a thread of its own, so it answers even while a turn runs. A model your account can't use (a data policy that refuses it, no tool support, no credits) fails then, and the chat gives the provider's reason (`plan · <model> · can't use: <reason>`) — not on the first real message. Pick another.

## Spend

Every model call is priced before the next request. Roll-ups: session, turn, mode, connection. Persisted in `spend.jsonl`.

Overrides must supply both `input_per_million` and `output_per_million`; all supplied rates must be finite and nonnegative. Missing or invalid rates remain unknown. Explicit zero is valid for a free model.

Sources, high wins: your own price for the model (`[pricing."<model>"]`, or set on a screen, below) → the connection's own model list, where it prices the cache (OpenRouter's catalog does) → the shipped tables (Grok, Claude, GPT, read against the providers' price pages) → the pulled catalog, for a model the tables don't know. What the provider itself says the request cost wins for that turn: OpenRouter sends `usage.cost` and SpaceXSI `cost_in_usd_ticks` on every response. A model list that gives only input and output fills a model the book does not know; it never replaces a known cache rate.

The pulled catalog is the public [models.dev](https://models.dev) list: input, output, cache read and cache write per model under each provider's own ids. Ryter pulls it at most once a day when it starts, on a thread of its own, into `~/.ryter/prices.json`, and `ryter doctor` says how old it is. Turning it off (`c` in `/spend`, *Price catalog* in the window's *Settings* → *Models*, or `[spend] catalog = false`) stops the pull and leaves a file pulled earlier unread; the shipped tables then price what they know. Each built-in connection takes its provider's rows (`spacexsi` → xai); an `openai_compat` or local connection takes a row every provider that has it agrees on.

Unknown rates show `$?.??` plus token counts. Ryter never invents `$0.00` for an unpriced model.

A call with no price is kept and counted in tokens, and the session's total reads as a floor from then on. Give the model a price: in `/models`, `→` on its row opens its window and price; Enter on *price per M tokens* takes input and output, then cached and cache write if wanted, on one line (`3 15 0.3`), and `d` clears it. In the window, *Settings* → *Models* → *Windows and prices* has the same as fields, with *Save* and *Clear*, for each model in use and any other you add by id. Both save to `~/.ryter/models.toml`, which is read after `config.toml` and wins over it for the models it names (a trusted project's `.ryter/config.toml` still wins over both, and the screen says so when it does); `config.toml` is never written, and a price set there stands for every model `models.toml` does not name. By hand, in `config.toml`:

```toml
[pricing."claude-sonnet-5"]
input_per_million = 3.0
cached_per_million = 0.3        # cache reads
cache_write_per_million = 3.75  # cache writes (Anthropic: 1.25x input)
output_per_million = 15.0
```

Where a router names the host that served a call, as OpenRouter does on every response, the host is recorded beside the cost: `/spend` has a row per connection and host under *by host* (`openrouter · Baseten`, `openrouter · Wafer`), `ryter spend` prints `via <host>` on each line, and `spend.jsonl` carries it as `host`. On OpenRouter the host sets the price, and [the connection's routing rules](#keys-and-connections), set with `r` in `/provider`, choose it. The price in `/models` is OpenRouter's own list price for the model, which is its cheapest host's; the host that answers you may charge many times that, and an account that limits its hosts (zero data retention, for one) may never reach the cheapest. Spend is always what was charged. The first time a host charges more than twice the list price for a call, the chat says so, with both figures and where the choice is made.

Prompt caching is priced in parts: cache reads at the cached rate, cache writes at the cache-write rate, the rest at the input rate. Each rate falls back to the input rate when unset. The counts come from the provider's usage report on every wire: Anthropic's `cache_read_input_tokens` and `cache_creation_input_tokens` (added back into the prompt count, which leaves them out), OpenAI's and OpenRouter's `cached_tokens` and `cache_write_tokens`, SpaceXSI's `cached_tokens` (it does not charge for writes). Both counts are in `spend.jsonl`, `ryter spend`, the spend panel and its CSV, so a turn can be checked against the provider's console. Where a provider bills a long-context prompt higher (SpaceXSI from 200k tokens, OpenAI over 272k, Claude Haiku 5.5 over 100k), the whole request is priced at that tier, reads and writes included.

Cancelled or failed streams keep any reported usage and estimated cost as a lower bound. If the final accounting is missing (an `Esc` on a reply usually cuts it off), the session's total is a floor from then on and is shown as one: `≥$0.72`. The chat says so when it happens, and the session goes on.

**The spend review** (0.75.0) is one view of a session's `spend.jsonl`, made by the same code for `/spend`, the window and `ryter spend --json`, so all three show the same totals and rows. It is a review: it says what was spent, how fast it came and how well the cache held, and nothing on it limits, warns or suggests.

- **Groupings.** By mode, connection, host (`connection · host` where a router names who served the call, as *by connection* has listed it), model, tool, MCP server, turn, day and month (UTC, as the project's month). Each row has calls, input, output, cached and written tokens, cost, the cache hit rate, the median time to first token and tokens per second.
- **Under a mode.** A scout's rounds, a side question's (`/btw`) and the commit message's draft are counted in the mode that asked, and listed under it as rows of their own. Compaction makes no model call, so it has no row: it shows as the reason for the cache miss after it.
- **By tool** is what the call's answer asked for. A call that asked for two tools is a call in each, its tokens and cost split evenly, so the rows add up to the total; *no tool* is a call that answered without one. *By MCP server* is the same for the servers `use_tool` named, and lists only calls that named one.
- **Speed.** Each call records `ttft_ms`, from sending the request to the first token of its answer (text, reasoning or a tool call), and `duration_ms`, to the end of its stream. A request the provider refused for a while (a rate limit, an overload) and that Ryter sent again is timed from the attempt that was answered, so the wait between attempts is not counted as the provider's latency. Tokens per second is the output tokens over the time from the first token to the end, so a slow start is counted in the TTFT and not in the speed.
- **Cache hit rate** is cached input tokens over input tokens, of the calls whose provider reported usage, for the models that have reported a cache in the session (cached or written tokens). A provider that never reports one, such as a local server, shows `—`, not 0%.
- **The last cache miss** is the conversation's last call (not a scout's, a side question's or a draft's) that read nothing from the cache, and why. Ryter knows why because it built both requests: it compares each call's model, system prompt, tools and messages with the call before (by hash; nothing is kept) and writes what changed on the row as `cache_change`: `first call` (none before it in this process), `model changed`, `compaction` or `rewind` (the conversation was rewritten since), `system prompt changed` (memory, rules or the map), `tools changed` (a mode with other tools, an MCP server come or gone), `conversation changed` (the earlier messages differ for another reason). A miss with nothing written is `unknown`: the provider's cache expired or was evicted. It is `no cached tokens reported` when the model never reported a cached token in the session at all.
- **Estimates.** Token counts are the provider's usage report. When a call ends with none, the row keeps Ryter's estimate instead of zero (the prompt's bytes and the answer's, over 4), marked `estimated`, and every figure that includes one is shown with `≈`. An estimate is never priced, never taken for the conversation's size, and left out of the hit rate and the speed.
- **CSV.** `e` in `/spend` (and the window's export) writes a `total` line and then every grouping: `group,name,calls,input_tokens,output_tokens,cached_tokens,cache_write_tokens,usd,unpriced,estimated,cache_hit_rate,median_ttft_ms,tokens_per_second,under`. The first nine columns are those the export had before; `group` names the mode grouping `mode` (it was `role`) and the per-host rows `host` (they were `connection`). A row under a mode names it in `under`. Rates are fractions, empty where nothing was measured.
- **Older rows** read as they are: a row written before 0.75.0 has no turn, tools, speed or cache note, and is listed under *not recorded* where those are asked; a scout's is still a scout's by its `scout` mark. The new fields are additions to `spend.jsonl`, written only when they say something.

**In the TUI.** `/spend` opens on the session: its total, the line `cache hit 83% · median TTFT 850 ms · 42 tok/s`, the last cache miss (`last cache miss: rewind (turn 4, claude-opus-5.5)`), then one grouping as a table with the columns *calls*, *input*, *output*, *cached*, *written*, *hit*, *TTFT*, *tok/s* and *usd*. The line above the table names the groupings and picks out the one shown; `g` goes to the next and `G` back: mode (its scout, `/btw` and draft rows under it, marked `└`), connection, host, model, tool, MCP server, turn, day and month. Day and month list the session's days in order, so a session that ran over several days shows each. On a narrow screen the token columns go first (written, cached, input, output); the hit rate, the speed and the cost stay. `e` writes the CSV to `~/.ryter/exports/spend-<session>-<time>.csv`, readable by you alone as a session's export is, and the chat and the panel say where. The `$` drawer has the same speed line, and `/context` has the last cache miss on one line under the message count, once there has been one.

`ryter spend` prints the session's cache hit rate, median TTFT and speed under its lines, and the last cache miss.

**In the window**, the cost chip in the title bar (or *spend* in the command palette) opens the **Spend sheet**: the session's total and calls, the cache hit / median TTFT / speed line, the last cache miss, and a table for one grouping at a time, chosen along its top (mode, connection, host, model, tool, MCP server, turn, day, month), with the columns calls, input, output, cached, written, usd, hit, ttft and speed. A mode's scout, `/btw` and draft rows sit under it, marked `└`. The words and figures are those of `/spend` and `ryter spend`, from the same shared code. While the sheet is open each call redraws it. *Export CSV* writes the same CSV as `e` in `/spend` to `~/.ryter/exports/spend-<session>-<time>.csv`, readable only by you, and the sheet's foot says where, with *Copy*. The Context sheet notes the last cache miss too (`last cache miss: rewind (turn 4, opus)`). Neither sheet limits, warns or suggests anything.

**No spend limits.** Ryter tracks what every call costs and never stops or asks on cost: no budget, no per-message or monthly limit, no warning level, in the TUI, headless or the bench. Cost is reviewed where you go to look for it, `/spend` and `$` on an empty prompt, not on the main screen. A config or settings file from an earlier version that still sets `session_budget_usd`, `turn_usd`, `month_usd`, `warn_usd` or `[scout] max_usd` loads, and those keys are ignored. `/budget` opens `/spend`. `[spend] enabled = false` still counts in memory and prints a warning.

**Project cost.** A project is its git repository (the folder, outside one), so sessions started in any subfolder count toward it. When the project is a repository around the folder you started in, the `$` drawer names its project column for that folder. `p` in `/spend` switches to the project view: the total across sessions, this month, and breakdowns by mode, model, and month. A project that was worked on in crew mode, before it was removed, also shows what that cost. `ryter spend --project` prints the same. Nothing extra is recorded: every call is already in its session's `spend.jsonl`, and a running total in `~/.ryter/projects/` means only new lines are read. Calls with no known price are counted and shown (`$14.20+`), never added as $0.

`/spend` is a panel: the session's total, speed and last cache miss, and a table by any of the review's groupings (`g`); `p` switches to the project; `e` exports CSV to `~/.ryter/exports/`. `ryter spend` prints the roll-up on the CLI.

## Slash commands

Type `/` to open the palette; every built-in has a one-line description there. Configuration commands open panels: `/settings` `/provider` `/models` `/mcp` `/skills` `/rules` `/hooks` `/sessions` `/storage` `/spend` `/theme` `/tools` `/permissions` `/context` `/doctor` `/benchmark` `/help`. `/changes` and `/commit` open panels too (see [Review and commit](#review-and-commit)). Direct commands act immediately: `/undo [force]` `/redo [force]` `/copy [n]` `/btw <question>` `/attach <path>` `/new` `/rename <title>` `/compact` `/cancel` `/update` `/quit`. Near-duplicates are hidden aliases (`/resume` → `/sessions`, `/model` → `/models`, `/connections` → `/provider`); `/delete [id]` stays as a hidden direct command.

User-invocable skills and `~/.ryter/commands/*.md` join the palette under **skills**. Built-ins win on a name clash.

**Your commands everywhere.** A line that starts with a command name is read the same way wherever it comes from: typed in the TUI, sent from the window, `ryter -p "/tidy src/main.rs"`, or a `ryter_prompt` call over inbound MCP. In that order:

1. A built-in runs (`/models`, `/rules`, `/open` in the window, and the rest). `/rules <what to remember>` runs the built-in `rules` skill with your words.
2. A command that was removed says what took its place: `/review` and `/audit` say the audit and scribe modes are gone, `/test` and `/crew` likewise. A command or skill of your own with one of these names never runs from a slash line; the palette marks it *(shadowed)*.
3. Your skill, then your command, of that name runs: `~/.ryter/commands/tidy.md` runs as `/tidy x`.
4. Any other name is an unknown command, and nothing is sent. A line whose first word isn't a name (`/etc/hosts is wrong`) is an ordinary message.

`ryter -p` and inbound MCP refuse a built-in (`/models is a command of the TUI and the window`), a removed command and an unknown one with a message and exit code 1, before anything is sent or spent. In the window, `/` in an empty box or `Ctrl+K` opens the palette, which lists **Your commands** and **Skills** below the built-ins; type the name, then its arguments (`tidy src/main.rs`), and `Enter`. A slash line typed or pasted into the message box and sent works too. *Settings > Skills & commands* has **Run** on each one that can run: it asks for the arguments when the command takes some, and sends it as your next message.

## Web search

`web_search` looks where you tell it to. Two providers are built in. The easy way: `/provider`, then the **web search** row under the connections. Enter offers Tavily, SearXNG or off; Tavily goes on to the key prompt, SearXNG asks for your server's address. The choice is saved to `~/.ryter/settings.toml`, which wins over `[search]` in `config.toml` (and every TUI save copies the provider there, so after the first one `settings.toml` is the file that counts). The same can be written in `~/.ryter/config.toml` by hand:

```toml
[search]
provider = "tavily"      # a key, generous free tier; then: ryter connections set-key tavily
max_results = 5          # 1 to 10

# or a server of your own:
[search]
provider = "searxng"
url = "http://localhost:8080"
```

**Tavily** needs a key, stored like a connection's: `ryter connections set-key tavily`, `/provider set-key tavily`, or `TAVILY_API_KEY`. **SearXNG** needs nothing but the address of your server, which may be on this machine (`docker run -d -p 8080:8080 searxng/searxng`; its `settings.yml` must list `json` under `search.formats`). Either way the model gets the same thing: titles, addresses, dates where the provider gives one, and a snippet of each result; `max_results` on the call overrides the configured number. With no `[search]` section the tool refuses and says what to set, so a fresh install searches nowhere until you choose. A key saved with `/provider set-key tavily` is used by the running session at once; one saved from another terminal with `ryter connections set-key tavily` is read at the next launch. A project's `.ryter/config.toml` cannot set `[search]` or `[features]`: where the web tools reach is yours alone, as the gate's rules are.

**Reading a page.** `web_fetch` returns an HTML page as text the model reads well: headings as `## Install`, list items, table cells between ` | `, code in backticks and fences, links as `[text](address)`, the page's title on top, and only what the page marks as its content when it marks it (`<main>`, or `<article>` when the articles hold most of the page's text, so a teaser or a comment in one is not taken for the page); scripts, styles and menus outside the content are left out. Anything else (plain text, JSON) comes as it is. A long page comes a part at a time, 24,000 characters at most: the part ends with a line such as `[chars 0–24000 of 95000; more at offset 24000]`, and the model asks for the next with `offset` (and a smaller part with `max_chars`). A page that fits comes whole, with no such line. The row shows which part came back, the same in the TUI and the window: `fetch  https://… (from char 24000)` and, when it is done, `chars 24000–48000 of 95000`. The addresses it refuses are unchanged.

The plan mode has `web_search` and `web_fetch`; the build mode does not. For what version of a dependency is current, and what is known against it, plan mode has `check_package`, which asks the registries and OSV.dev directly and needs no provider.

## MCP

**Outbound.** `[mcp_servers.<name>]` stdio children. The model discovers them with `search_tool` and calls one with `use_tool`. Child env does not inherit API keys unless that server’s `env` table asks. In the TUI, `/mcp` is a panel: `Enter` toggles a server, `r` on a server's row reconnects that server (on the **inbound** row it reconnects them all), `d` removes it (it asks; `Enter` removes, `n` keeps), `e` edits it, and `Enter` on the trailing `+ add server` row walks name → command → args → env → timeout → review. At *env*, type a variable's name and Enter, then its value: the value is typed into the panel, shown as dots and never in the composer, and is not shown again once saved. Retype a name to replace its value, or `-NAME` to remove it; an empty Enter goes on. `e` walks the same steps filled in with what is saved: a saved value shows as `•••••••• (saved, kept)` and is kept unless typed again. *timeout* is the seconds a tool call may run (empty for 120). Saving an edit reconnects the servers, the edited one with what was saved. Each server row shows its live state: `connecting…`, `up · 5 tools`, `down: …` or `disabled`. A server that stops on its own (killed, crashed) is shown down within a second, with why, without waiting for the model to call it; with a down server selected, the line under the list gives the whole reason. The rail shows `MCP 2/3 up` when a server is turned on, in red while one is down.

In the window, *Settings* → *MCP* has the same: each server's state as a chip (the reason under the list when one is down), and *Reconnect* and *Edit* beside each. The form under the list adds a server, or edits the one chosen: name, command, arguments, timeout, and its environment, one variable to a row with the value in a password field. The window is sent the names of a server's variables, never their values: a saved value shows as dots and is kept unless typed again. *Save and reconnect* saves it to `~/.ryter/mcp.toml` and starts the servers again. In either screen, arguments are separated by spaces; one that has a space in it goes in double quotes (`--root "/home/u/My Projects"`), and an edit shows saved ones that way. `mcp.toml` holds env values, so it is written mode 0600, owner only. Neither screen writes `config.toml`.

`search_tool` matches every word of its query against a tool's name and description, and lists each tool's arguments. A server has 60 seconds to start and list its tools. A tool call may run for 120 seconds, or for the server's `timeout_secs`:

```toml
[servers.browser]            # ~/.ryter/mcp.toml ([mcp_servers.browser] in config.toml)
command = "npx"
args = ["-y", "@playwright/mcp"]
timeout_secs = 300
```

Esc stops a call at once. Ryter then tells the server it stopped waiting, and skips the late reply if one comes. If a server exits, the tool error says so, with the last thing it wrote to stderr; `/mcp` → `r` on its row (or *Reconnect* in the window) starts it again and lists its tools afresh.

**Inbound.** `/mcp` → **inbound** shows the listener state and the links a client needs:

- stdio: `ryter mcp serve`
- unix attach (this TUI): `unix:///…/ryter.sock`
- TCP: `127.0.0.1:8765` plus a bearer token (`initialize.params.token`)
- snippet: `{"mcpServers":{"ryter":{"command":"ryter","args":["mcp","serve"]}}}`

Enter on **token** creates or rotates a `ryt_…` secret stored in `~/.ryter/keys/mcp-inbound.toml` (mode 0600); it is masked until you press `v`. A client using the old value is refused from the next start. Enter on **stdio command** or **client snippet** puts it on the clipboard and shows it in the chat. Enter on **tcp bind** turns TCP on at `127.0.0.1:8765` (making a token first if there is none, and turning inbound on, since TCP comes back at each start only with it) and listens at once; the address is edited in `/settings`. Live flags persist in `~/.ryter/mcp.toml` (does not rewrite `config.toml`).

In the window, *Settings* → *MCP* → *Inbound* has the same controls: the inbound switch (from the next start), *TCP* with its switch and address (turned on, it listens at once and turns inbound on too; an address Ryter won't listen on, such as `0.0.0.0` or `localhost:8765`, is refused and not saved; a changed address takes effect at the next start; off stops it at the next start), the token with *Reveal*, *Copy*, and *Rotate* (it asks first), and *Copy* beside the stdio command and the `mcp.json` snippet.

Another agent can also spawn `ryter mcp serve` (stdio), or `ryter serve --socket /tmp/ryter.sock` or `ryter serve --bind 127.0.0.1:8765`. Tools: `ryter_prompt`, `ryter_status`, `ryter_spend`, `ryter_cancel`. Resources: `ryter://session/transcript`, `ryter://session/spend`. The transcript is a plain-text snapshot of the active conversation, refreshed after worker operations. During a running turn it shows the previous snapshot. It retains recent messages within 64 KiB, at most 4 KiB per message, with explicit omission notices. Stored provider credentials are not included; conversation content is shared with authorized MCP clients.

TCP requires `--token` (or `RYTER_MCP_TOKEN`) on `initialize.params.token`, within ten seconds of connecting. Binding `0.0.0.0` / `::` requires `--i-mean-it`. The token is authentication, not encryption: the connection is a plain socket, so keep it on this machine or a network you trust, and put a tunnel in front of it for anything else. It is a line of JSON-RPC per message, not MCP's HTTP transport.

A listener serves 32 connections at once and tells the next one it is busy. A line from a client can be 4 MiB and a line from an outbound server 32 MiB: past that the connection ends with an error saying so, and an outbound server is stopped until `/mcp` reconnects it.

`ryter mcp serve` uses a restricted always-approve: workspace file edits, read, grep, tests; deny `rm -rf`, credential paths, work outside cwd. `--always-approve` only widens this if `[mcp] allow_dangerous = true`.

Status and spend remain available during a prompt; the CLI reports the last completed turn’s snapshot. A second MCP prompt receives a busy response while one is active. Closing the prompt connection cancels its pending work.

`[mcp] inbound = false` disables the server. Esc or `/cancel` (or `ryter_cancel`) stops the in-flight turn and kills bash process groups.

## Customization

| Kind | Where |
| --- | --- |
| Prompt | `prompts/solo.md`, the one prompt every mode shares; override with `~/.ryter/prompts/solo.md`, then a trusted project's `.ryter/prompts/solo.md` |
| Rules | `~/.ryter/RYTER.md` for every project; `RYTER.md` and `AGENTS.md` at a project's top for that project, and in its folders for each folder. See [Your rules](#your-rules). |
| Skills | `/skills` panel. Files: `~/.ryter/skills/<name>/SKILL.md` (front matter `user-invocable`, `model-invocable`, `arguments`, `allowed-tools`, `paths`; see [Skill front matter](#skill-front-matter)), and Claude Code's `~/.claude/skills` (see below). Under the list, the highlighted skill's front matter. `Enter` runs (optional args), `e` opens the file in `$EDITOR`, `a` writes a stub, `d` deletes a user skill (not a project overlay or a built-in one; it asks, and `Enter` deletes). In the window: *Settings > Skills & commands*, each row with its front matter under it, and **Run**. |
| User slash | Same `/skills` list (`command` rows). `~/.ryter/commands/<name>.md` (`$ARGUMENTS`, and `arguments` as for a skill) |
| Hooks | `/hooks` panel. `a` adds: event (`PreToolUse`, `PostToolUse`, `SessionStart`) → command or URL → optional matcher. `d` removes. Live list is `~/.ryter/hooks.toml` (does not rewrite `config.toml`). Command gets JSON on stdin; exit 2 or HTTP 403 denies. A URL must start with `http://` or `https://`. In the window, Settings > Hooks has the same form: *Calls* chooses a command or a URL. Only the hook being added is checked, so a hook already in the files that Ryter can't run (an event from another tool) can still be removed in either screen. |
| Themes | `/theme` panel previews as you move: `dark`, `light`, `default-16`, or `~/.ryter/themes/<name>.toml`. `Enter` persists to `~/.ryter/settings.toml`. `NO_COLOR` or a 16-color `TERM` degrades automatically. |
| Project map | *map chars* in `/settings`, Settings → Session in the window, or `[map]` in `config.toml`: `chars` (12000) bounds the map of the project put in front of the model at a session's start; `0` leaves it out. See [Context](#context). |
| Ignore files | `.ryterignore` in the project (gitignore syntax, at the top or in any folder) leaves paths out of the map, `grep`, `glob` and `list_dir`. **Not a security boundary.** See [Ignore files](#ignore-files-ryterignore). |
| UI | `[ui]` in `~/.ryter/config.toml`: `username`, `theme`, `reasoning`, `mouse`, `panel`, `colors`, `timestamps`, `line_numbers`, `receipts`, `open_pages`. All optional; unknown keys warn once at startup. See `config.example.toml`. Most are rows of `/settings` too; `colors` (`auto`, `truecolor`, `256`, `16`, `mono`) is also in the window's Settings → Appearance. |

Project `.ryter/` overlays apply only after `ryter trust` (cwd is recorded in `~/.ryter/trusted.json`). Untrusted projects still load `RYTER.md` / `AGENTS.md`.

Skill example:

```markdown
---
name: diffcheck
description: Review the current diff
user-invocable: true
---
Look at `git diff` and report findings.
```

### Skill front matter

| Key | What Ryter does with it |
| --- | --- |
| `arguments` | The arguments the skill or command takes, in order: `arguments: [file, target]` or a `- file` list. Claude Code's `argument-hint: [file] [target]` is read the same way. The palettes and both skills lists show them as `<file> <target>`. When it runs, the words after the name are bound in order, the last taking the rest of the line: `$file` or `${file}` in the body is replaced, as `$ARGUMENTS` is by the whole line. A body with no placeholder gets the arguments after it, one `- name: value` line each. An argument left without a value is said in one line before it is sent. Other `$` signs (`$HOME`, awk's `$1`) are left alone. |
| `allowed-tools` | Narrows the tools offered for the turn you run the skill in (`/name`, the palette, or **Run**): only the tools the mode offers and the skill lists, plus `load_skill` so it can read its own files and the tools a mode needs to ask, plan and move between plan and build (`ask_user`, `todo_write`, `request_hat`, `present_plan`), so a skill run in plan or auto mode can still reach build. It never adds a tool. A call to any other tool is refused unrun, and a line in the chat says which tools the turn has. Claude Code's names map to Ryter's (`Read` → `read_file`, `Edit`/`MultiEdit` → `search_replace` and `patch`, `LS` → `list_dir`, `WebFetch`/`WebSearch`, `TodoWrite`, `Task` → `scout`, `mcp__…` → MCP's `search_tool` and `use_tool`); a pattern in brackets (`Bash(git log:*)`) gives the whole tool, and the gate still judges every command as always. A name that is none of Ryter's is shown in the skills list and ignored. The next turn has every tool again. When the model loads a skill on its own with `load_skill`, nothing is narrowed. |
| `paths` | Globs from the project's top: `paths: ["src/**/*.rs", "*.toml"]`. A glob without a `/` matches a file's name at any depth, and one ending in `/` is the whole folder. A skill with `paths` is *offered where the work is*: it is not in the skill list in the model's instructions (so they stay the same, and so does the cache); instead, the first time in a session that the model reads (`read_file`, `list_dir`) or changes (`write`, `search_replace`, `patch`) a file under one of them, that call's result ends with a line naming the skill and its description and telling the model to load it. Each skill is offered once a session. It can still be run with its slash command, and `load_skill` loads it at any time. |
| `model` | Read and ignored: the model is your choice (`/models`, or Settings > Models). The skills lists show it as ignored, and running the skill or command says so in one line. `model: inherit` says nothing. |

**Skills the model uses on its own.** The model's instructions list every skill it may use, by name and one-line description, and it loads one with `load_skill` when a task calls for it. You can still start any skill yourself with its slash command. `model-invocable: false` keeps a skill to the palette. Write the `description` as when to use the skill, because that line is how the model decides. A skill in `~/.ryter/skills`, or in a trusted project's `.ryter/skills`, replaces a built-in skill of the same name.

**A skill's own files.** A skill kept as a folder (`<name>/SKILL.md`) can hold more files, such as a template, a checklist or a script. When the model loads the skill it sees their names, and it reads one with `load_skill` and `file`. It can read only files inside that skill's folder: no `..`, no absolute paths, and no links that lead out. Each file can be up to 256 KB.

**Built-in skills:** Ryter ships with three: `canvas`, `init` and `rules`.

**Claude Code's skills.** Ryter also reads the skills you keep for Claude Code, so one folder serves both: `~/.claude/skills`, and a trusted project's `.claude/skills`. On a name, Ryter's own folder wins: the order is built in, `~/.claude/skills`, `~/.ryter/skills`, the project's `.claude/skills`, the project's `.ryter/skills`, later winning. A skill linked into both is one skill. Claude Code's front matter is understood: `disable-model-invocation: true` keeps a skill to the palette as `model-invocable: false` does, and a `description` written over several lines (`description: >-` and indented lines) reads as one line. A project whose only skills are in `.claude/skills` is asked about the first time, as one with a `.ryter/` folder is. `~/.claude` is read when Ryter's home is `~/.ryter` (not under `RYTER_HOME` elsewhere); `read ~/.claude files` in `/settings` (`[features] claude = false`) turns all of this off.

### Your rules

Ryter keeps your standing rules in two plain Markdown files, and puts both into the model's instructions on every message, whichever mode it is in:

- **`~/.ryter/RYTER.md`:** your rules for every project. How you like work reported, what to ask before doing, spelling, tone.
- **`RYTER.md` and `AGENTS.md` at the top of a project:** rules for that project. When it has both, both are read, `RYTER.md` first and then `AGENTS.md`, each under its own path, and where they differ `RYTER.md` wins.

Your rules come first, and where the two differ the project's win. You can edit either file by hand at any time. Ryter loads up to 32 KB of the every-project file. `~/.ryter/RYTER.md` may be a link to a rules file you keep elsewhere (a dotfiles or rules repository): Ryter reads it, and a change saved from `/rules` or the chat is written to that file, which keeps its permissions, the link left as it is, and the card that asks names that file. A link that leads to Claude Code's `CLAUDE.md`, or to the file it links to, or anywhere in `~/.claude`, is Claude Code's file too: read as your rules, shown read-only in `/rules`, and never written.

**Claude Code's rules file.** While there is no `~/.ryter/RYTER.md`, Ryter reads Claude Code's `~/.claude/CLAUDE.md` as your every-project rules, so one file can serve both; the 32 KB holds for it too. Other tools read that file, so Ryter doesn't change it: `/rules` shows it read-only (`e` opens it in your editor), and the model tells you what to change instead of saving. Starting `~/.ryter/RYTER.md` gives Ryter rules of its own, which are then read instead. A `RYTER.md` that links to the same file is read once, and is Claude Code's file as much as Ryter's, so it isn't written either. `read ~/.claude files` in `/settings` turns this off.

**A folder's own instructions.** In a monorepo, a folder can keep its own `RYTER.md` or `AGENTS.md` (`pkg/a/AGENTS.md`). These stay out of the model's instructions, which keeps them the same from message to message and the provider's cache whole. The first time in a session the model reads, lists or searches in that folder or below it (or writes there), the file's text comes with that tool's result, labelled with its path, once a session, and once more after the conversation is compacted, since compaction shortens old tool results. Files in the folders above it, below the project's top, come too, the outermost first. A new or resumed session is given them again. Folders the map skips (`node_modules`, `target`, and the like) are passed over.

**Imports.** A word `@path` in any of these files brings that file's text in, after the line that names it: `See @docs/style.md.` The path is taken from the file's own folder. Only a file inside the project is imported, and a link anywhere on the way is refused; so are imports that loop, imports more than five deep, and what goes past the file's 48 KB. A refused import leaves a one-line note where its text would have been. A word that names no file there (`@types/node`, a person's handle) is left as it is, and nothing in `code` or a fenced block is an import.

Whether a project is trusted changes nothing here: its instruction files are read either way, as before.

**The `/rules` panel.** `/rules` opens both files, one at a time, with no model involved:

- **Tab** switches between *every project* and *this project*. The line under the tabs names the file and says how many rules it holds.
- **`a`** adds a rule under the selected line. What you type becomes a bullet; a line you start with `#` is kept as a heading.
- **`d`** removes the selected line, after you answer `Enter` (`n` keeps it).
- **`e`** opens the file in your editor (`$VISUAL`, then `$EDITOR`, then `vi`).

The first rule you add creates the file. For this project that is `RYTER.md`, unless the project keeps only an `AGENTS.md`, which is then the one added to. A change takes effect from your next message.

**Saving a rule from the chat.** Say how you want something done from now on, such as "from now on, answer in British spelling", or type `/rules <what to remember>`. The model loads the built-in `rules` skill and changes the every-project file with the `update_rules` tool. Before anything is saved, Ryter shows you the change line by line and asks:

- **The prompt holds the whole change.** Every added and removed line is there, and long lines are wrapped, not cut. This file isn't in your project, so `/changes` never shows it; the prompt is the only place to read the change.
- **A change longer than the prompt scrolls.** `↓` and `PgDn` move through it, `↑` and `PgUp` go back, and a line under the change says how many rows are left.
- **Only `Enter` saves it, and only once every row of the change has been on screen.** Before that, `Enter` tells you there is more to read. Ryter counts the rows it has drawn, not the keys pressed, so holding `PgDn` or pressing it many times at once skips nothing: each screenful starts where the last one ended. If you resize the window part-way through, the reading starts again from the top.
- **In a window too small to show any of the change,** the prompt says so, and `Enter` does nothing until there is room. There's no "always" for this prompt, and `--always-approve` doesn't skip it, because the file steers every later session.
- **The rules are plain text.** A change holding a character the screen wouldn't show as it is (a control code, an invisible character, or one that reverses the direction of text) is refused before you are asked.
- If you say no, the file is left as it was, and the model is told so.
- In a headless run (`ryter -p`) nobody can answer, so nothing is saved.
- Under `--sandbox` the file can be read but not changed. The model's shell commands run in the same sandbox, and a rules file the sandbox could write would need no asking.
- If you edit the file by hand while the question is on screen, nothing is saved over your edit.

The file may be a link to one you keep elsewhere, such as in a dotfiles folder. A link to anything inside Ryter's own folder is not read as rules, because that folder holds your keys. Under `--sandbox` a link isn't followed, so linked rules are left out there unless the file they point at is inside the project. If `RYTER_HOME` puts Ryter's folder somewhere else, the prompt and the model name the file where it really is.

A rule saved this way takes effect from your next message. For a rule that belongs to one project, the model edits that project's `RYTER.md` with its ordinary file tools, under the usual approvals for an edit.

**Drafting a project's file: `/init`.** In a project with no `RYTER.md` yet, `/init` has the model draft one. It runs the built-in `init` skill, which the model never loads on its own. The model reads the project (the map, the README, the manifests, the CI workflows, the run file and a few source files) and drafts a short file: what the project is, its build, test, lint and format commands as they are run there, the folders that matter, the conventions a newcomer would get wrong, and what has to pass before a change is done. It leaves out what it could not find rather than guess, and says so. It drafts `AGENTS.md` instead when the project already keeps one and no `RYTER.md`, and changes to the file when it already exists.

Nothing is written unasked. The model shows you the whole draft in a question (`ask_user`), headed by where it would go, with three answers: *Change something* (say what, and it asks again with the new draft), *Don't write it* and *Write it*, in that order, so the first answer never writes. In the TUI a draft longer than the card scrolls above the answers with PgUp/PgDn, and no answer is taken until its last line has been on screen. Only after *Write it* does it write the file, switching to build mode first if it was in plan mode (you answer that switch too). The write is an ordinary edit: it goes through the gate as any new file in the project does, so under `ask` you see it on a permission card with its diff, and it is in `/changes` and `/undo` like any other. Ryter reads the file from your next message on. In the TUI type `/init` (it is in the `/` palette under the skills). In the window it is in the command palette (`Ctrl+K`, `init`), and *Settings* → *Rules* has a **Draft one** button under *This project's rules* while the project has neither file; it closes the sheet and sends `/init`.

### Pages (the canvas skill)

When a terminal isn't the right place for an answer (a report, a comparison, a chart, a plan to scan), the model builds a page. It loads the `canvas` skill, writes one self-contained HTML page, and shows it with `show_page`. You can also ask for one directly with `/canvas <what you want to see>`.

- **Where pages live:** `~/.ryter/pages/<session>/<title>.html`, outside your project. Deleting the session deletes its pages. Showing a page with the same title replaces it, so the model revises in place.
- **The chat links every page**, and Ryter opens it in your browser when there's a desktop. `[ui] open_pages = false` (`/settings` → *pages in browser*) keeps pages closed, and you get the link only. Under `--sandbox`, Ryter leaves pages closed too; open the displayed link yourself.
- **A page loads nothing from the network:** no scripts, fonts or images from the web, and no form posts. Ryter puts a Content-Security-Policy at the very top of every page, ahead of anything the page contains. Everything the page shows is inline.
- **Hooks see these tools too.** `PreToolUse` and `PostToolUse` hooks run for `show_page`, `load_skill` and `request_hat`, just as for `bash` or `write`. A hook can deny a page.
- **The skill tells the model** to use only facts from the session, to say where they came from, and to make the page work in light and dark and at phone width.

Tool output is bounded while it is read. Shell commands retain the first and last output bytes and report how much was omitted.

**Full output kept.** A tool result longer than the model is sent (32 KB) reaches it as its head and tail, and the whole of it is saved in the session's folder, `out/<call id>.txt`, or `out/<call id>-2.txt` and on when an earlier call had that id (the folder `0700`, the file `0600`, as private as the transcript beside it). The line where the middle was cut names that file, so the model reads the part it needs with `read_file` (`offset` and `limit`) or `grep` instead of running a long test suite again. That file is the one place in Ryter's own folder the read tools may open, and only this session's: another session's `out/`, a link out of the folder, and the shell (`cat`, `sed`) are refused as before, and nothing may write there. A shell command's capture still keeps its first and last 512 KB, so past a megabyte the saved file holds those and says what was dropped; a file read is already on disk and isn't saved again. The step's row says **full output saved (48 KB)** in both screens. In the TUI, `Enter` on an empty prompt opens the newest in a pager (`↑↓` and `PgUp`/`PgDn` scroll, `←→` step to the conversation's other saved outputs, `Esc` closes); in the window, the line is a link that opens it in a read-only sheet. Both read only files in the open session's own `out/` folder. `/storage` counts the files with their session, and they go when the session is deleted. File reads support `offset` and `limit`; a line over 32 KB is shortened explicitly. Search skips lines over 64 KB and reports that its results may be incomplete. Whole-file edit/diff tools stop at 2 MB; use a focused project command for larger files. Directory listings show at most 1,000 sorted names, and prompt memory includes at most 128 Markdown note files within its 48 KB total cap.

## Context

**The project map.** When a session's first turn begins, Ryter reads the project's folders and the signatures of its source files and puts them in front of the model: which folders hold what, and what each Rust, Python, TypeScript, JavaScript and Go file defines (public functions, types, classes and their methods, exports), with other source files named and data files counted. The model goes to the file instead of listing folders and reading files to find it, and the files it looks at once to find a thing no longer fill its context. Signatures only, no bodies, no line numbers and no default values (`def connect(password=…)`): it still reads a file before editing it. A path the gate holds secret (`.env`, a key file, a credential path, the dotfolders) is neither read for the map nor named in it. The map is held for the session, so the prompt's cached prefix survives the model's own edits, and remade when the conversation is compacted. It is bounded (*map chars* in `/settings`, Settings → Session in the window, or `[map] chars` in `config.toml`, 12,000 characters, about 3,000 tokens; `0` leaves it out): a large project is shown shallowest folders first with a line saying how many files were left out, and `glob` and `grep` find those. Hidden folders, what `.gitignore` names, and build output and installed packages (`target`, `node_modules`, `dist`, `venv`, `vendor`) are not in it. The scout gets the same map with its question.

### Ignore files (`.ryterignore`)

A `.ryterignore` file (gitignore syntax) at the top of the project, or in any folder below it, leaves what it names out of what Ryter shows the model: the project map, `grep`, `glob` and `list_dir`, on top of what `.gitignore` already leaves out. Use it for generated code, fixtures, data dumps or anything else the model has no reason to search. `list_dir` ends with a line saying how many entries it left out and by which file, so the model knows they exist. A folder named outright is still looked in (`grep` with it as its path, `glob` with it written out, `list_dir` of it), as for `.gitignore`.

**It is not a security boundary.** `read_file` still reads a file it names, and `bash` still reaches every file. What keeps a file from the model is the gate's secrets rule (`.env`, keys, credentials), not this file. Both screens say so wherever the setting or its count is shown.

- **On or off:** *.ryterignore* under *ignore files · not a security boundary* in `/settings`, or *Settings* → *Session* → *Ignore files* in the window (on by default). `[ignore] ryterignore` in `config.toml`.
- **Other tools' files:** the row under it (*.aider/.cursorignore* in `/settings`, *.aiderignore and .cursorignore too* in the window) reads `.aiderignore` and `.cursorignore` the same way, so a project set up for those tools needs no second file (off by default). `[ignore] others` in `config.toml`.

Both screens save these to `~/.ryter/settings.toml`, never `config.toml`, and the tools follow from the next call. The map is made at a session's start, so it follows from the next session (or the next `/compact`).

`/context` in the TUI, and the window's *Context* sheet, say how many paths the files leave out: `3 paths ignored by .ryterignore · not a security boundary`. A folder counts once, not what is in it, and a path `.gitignore` already leaves out isn't counted. The count comes from a walk of the project of at most 100,000 entries, kept for half a minute unless the top-level file changes. With both settings off the line says `ignore files off`.

**What Ryter has seen in the project.** Ryter also writes down, from what happened and never from what the model said, the project's commands and how they came out: each command the model ran that is a project verb (`cargo`, `npm`, `pytest`, `go`, `make` and their kind) or took over two seconds, and every command from the run file, with its runs, its last result and date, how often it passed, and what it took (the median and the range), plus a command that was not found on this machine, named as such (bash's and dash's "not found" both count). A command that carries what looks like a secret, a password or token in an option or an assignment, an auth header, a key by its shape, is not written down at all. And the last five sessions: when, their title, how many turns, which files they edited, and whether the check or the tests were passing at the end. A later session is shown this at its first turn, under "What Ryter has seen in this project", so the model sets its timeouts by the real durations, does not try the runner that is not installed, and knows what the last session left. The notes live in Ryter's home (`projects/<project>.observed.json`), not in the project, since durations and missing tools are facts about this machine; a session is not shown its own note.

`/context` lists what the system prompt holds, part by part, each with where it comes from and its size in tokens (the gauge's own estimate): *prompt* (shipped, or your own `prompts/solo.md`), *rules*, *instructions* (each file, and each file it imports), *decisions*, *skills*, *memory*, *machine*, *map*, *notes* (what Ryter has seen in the project) and *tools* (their schemas). Every folder's own instruction file is listed too: *in a tool result* once one has brought it, or *comes with the first read in* its folder. In the TUI, `↑` `↓` choose a row and Enter opens its file in a read-only pager (Esc comes back); `r` refreshes. In the window, the *Context* sheet (the *Details* link beside the gauge, or *context* in the palette) shows the same rows, and a row's file is a link that opens a read-only viewer, with *Back to Context*. Only a file the prompt holds is opened, and a project's file is read as the prompt reads it, never through a link.

`/context` also shows the active mode’s estimated context use, including tool schemas and an output allowance of up to one quarter of its window (at most 32,768 tokens). Its window comes from `[context_windows]`, a cached provider catalog, or a matching saved route. Without that information, the existing fallback is 500k for `grok-4.6` and 200k otherwise; these are estimates. For a model or local server with a different limit, set its window: `/models`, `→` on its row, then Enter on *context window* (`32768`, `32k` and `1m` all read; empty or `d` clears it), or the model's row under *Settings* → *Models* → *Windows and prices* in the window. When the window is assumed, `/context` points there, and the window's *Context* sheet has *Set the window*. Both save to `~/.ryter/models.toml`, never `config.toml`; `[context_windows]` in `config.toml` (`"your-model-id" = 32768`) still works, and a saved window wins over it for that model.

**A local runtime says its own window.** For a connection to a model server on this machine (kind `local`, which the `ollama`, `lmstudio` and `llamacpp` templates make, or an `openai_compat` connection whose address is `localhost`, `127.0.0.1` or `::1`), Ryter asks the server itself when it lists the models, and uses what it says as the window, in the catalog's place: a window you set yourself still wins over it. Ollama is asked with `GET /api/ps`, which says which models are loaded and, in newer versions, the length each runs at, and with `POST /api/show` for each model, for the `num_ctx` set in its parameters (what Ollama runs it at). LM Studio is asked with `GET /api/v0/models`: the length a loaded model is loaded at. llama.cpp's server is asked with `GET /props`: its `n_ctx`. Only a length the model really runs at is taken, never the most it was trained for: an Ollama model with no `num_ctx` that is not loaded runs at the server's default (`OLLAMA_CONTEXT_LENGTH`, often 4096), and an LM Studio model that is not loaded loads at LM Studio's default, and neither server says that length beforehand. Such a model's window stays assumed until the runtime says it (once it is loaded and the list is fetched again), or until you set it. The runtime is told apart by its answer (the port, 11434, 1234 or 8080, only sets who is asked first), and cloud connections are never asked. Nothing leaves the address the connection already points at.

- In the TUI, `/models` marks such a window `live` (`8.2k live` for `num_ctx 8192`), and the highlighted row's line says where it came from: `8.2k ctx (from Ollama's num_ctx · loaded)`. `/provider` asks each local connection's server as it opens, and `t` on the row asks again: the row says `Ollama · running · qwen3:8b loaded`, `LM Studio · running · no model loaded` or `Ollama · not reachable`.
- In the window, the model chip's list marks the window the same way (the row's tooltip has the full line; a window you set shows instead, unmarked, as in `/models`), *Settings* → *Models* → *Windows and prices* shows the line under the model and in its empty window field, and *Settings* → *Connections* shows the server's state under each local connection, asked again by *Test*.

The window measured this way is the one `/context` shows and compaction works to: a model run at 8192 tokens compacts at 85% of 8192, not of the 200k guess.

At 85%, compaction keeps your last four messages and everything after them, and folds what came before into an extract: the tools used, the files touched, and the earlier messages, yours and the model's. The extract is held to a tenth of the model's window. A last extract is folded into the next one, not carried whole, so a long session compacts to the same size however many times it has compacted. When the extract is over its size, the model's notes and Ryter's own are cut and then dropped, oldest first, before any of yours; a line in it counts what was left out. Older bulky tool results are shortened, and so are older bulky call arguments (a `write` carries its whole file), keeping the path. Tool identities and the newest call with its results stay intact. Ryter's own messages to the model (a check's result, "not done") don't count as your turns. `/compact` or `c` in the panel forces a pass; resume reads the rewritten conversation. If the resulting request still exceeds the window, Ryter stops before calling the provider. Choose a larger-window model or start a new session with the remaining task. The context gauge and `/context` headline use the provider’s last `input_tokens` once a call has reported usage; admission and compaction still use the bytes/4 estimate until the next provider count.

## Doctor and sandbox

`ryter doctor` (and the `/doctor` panel, which can save the report with `c`, and the window's *Settings* → *Doctor*) checks OS, tty, home, config, the built-in connections (key set/missing, never printed), the TLS roots and the proxy in use (see [Corporate networks](#corporate-networks-a-ca-file-and-a-proxy)), the price catalog (how many models, how old), spend catalog, git, Landlock, sandbox profile, and whether `.ryter/` is trusted. One check uses the network: *reach* sends one request, without a key, to the active connection's address (the TUI's and the window's session's; `ryter doctor` takes the connection the last session used), with the CA file and proxy in use. Any HTTP answer counts, a 401 included; a failure is said with its cause, and a certificate signed by an unknown CA says to set the CA file. In the panel and the window the row shows *checking…* until it answers (8 seconds at most). Nothing else leaves the machine. `ryter doctor --json` prints the same report as the window's sheet reads it (see [JSON output](#json-output)); either way it exits 1 when a check failed.

### Logs, crash files and bug reports

Everything here stays on your machine. Ryter sends nothing anywhere: no telemetry, no crash upload. A bug report is a file you send yourself, to whom you choose.

- **The log.** `~/.ryter/logs/ryter.log`, off by default. *log level* under *diagnostics* at the foot of `/settings`, or *Log level* in the window's Settings → Doctor, turns it on: `error`, `warn`, `info` (a session starting, each turn's start and end, compactions) or `debug` (each model call's tokens and each tool by name). Both save it to `~/.ryter/settings.toml` as `[logs] level`, never `config.toml`, and the log follows at once. It rotates at 2 MB and keeps 5 files (`ryter.log`, then `ryter.1.log` … `ryter.4.log`, oldest last), so it never passes about 10 MB. It never holds a key, a token or what was said: a line says a tool failed, not what it read; a turn ended, not what you asked. Your own keys are taken out word for word, and anything shaped like a key (`sk-…`, `Bearer …`, `api_key = …`, a password in an address) is replaced with `[redacted]`. Each line is one line, stamped in UTC with the program (`tui`, `window`, `cli`) and its process id. The notes the core always wrote there before 0.68.0 (a session starting, a cleanup) are `info` lines now, so they too wait for a level. In the window, a script error on the page (what shows as *Window error:*) is logged too.
- **Crash files.** When Ryter panics, the TUI puts your terminal back first (out of raw mode, the alternate screen and mouse capture), then writes `~/.ryter/logs/crash-<time>.txt`, whatever the log level, and says where it is. The file holds the panic's message, where in the code it happened, the backtrace, the version and the OS. Never the transcript. The newest 20 are kept. A debug build started with `RYTER_TEST_PANIC=1` crashes on purpose once its screen is up, to try this.
- **A bug report.** `b` in `/doctor`, or *Save a bug report* in the window's Settings → Doctor. It writes one `ryter-bug-report-<time>.tar.gz` into `~/.ryter/bug-reports`, or a folder you type (`Enter` on *folder* in the TUI, the *Folder* field in the window). It holds a README with the version and OS, the doctor's report, your config files and the config in effect with every key and token taken out (an MCP server's `env` and a hook's `headers` whole, and the value after a flag such as `--api-key` or `--token` on a server's command line), the two newest log files and the crash files. The session's transcript (`transcript.jsonl`, keys taken out) goes in only when you tick *Include this session's transcript* (`Space` or `t` in the TUI); it is off each time the form opens. If the window's session has crashed, *Save a bug report* still works: it reads the config from disk.

### Sandbox profiles

A sandbox limits which files the model's commands can reach. It is enforced by the system (Linux's Landlock), not by Ryter's own rules, so it holds even for a command Ryter would have allowed. Choose a profile with `--sandbox <profile>`, or in `/settings` → *sandbox*, which shows this comparison. A change applies the next time Ryter starts. The default is `off`.

| | `off` | `workspace` | `read-only` |
|---|---|---|---|
| Project files | read, write | read, write | read |
| The rest of your home folder | read, write | no | no |
| Your tools | yes | yes | yes |
| Your keys | by rule only | never | never |
| `/tmp` | read, write | read, write | read, write |
| Network | yes | yes | yes |
| Docker | yes | yes | yes |

**When to use each:**

- **`off`:** you are watching each step. Ryter's own rules still apply: destructive commands ask; supported toolchains and project commands can run without asking. The gate refuses direct reads of protected credentials. Nothing stops a command you approved from reaching the rest of your machine.
- **`workspace`:** tools run without asking (`/tools always`, `--always-approve`, `ryter serve`), or you are working on code you don't trust. Commands can write the project, scratch directories, allowed tool caches, and the active session’s notes and pages, and read its saved tool output (`out/`).
- **`read-only`:** you only want a review. Nothing in the project can be changed either, which also means nothing can be built into it.

**What "your tools" means.** Under `workspace` and `read-only`, commands can read and run:

- system folders (`/usr`, `/bin`, `/etc`), and where package managers install (`/opt`, `/nix`, `/snap`, Homebrew);
- toolchains under your home folder: `~/.cargo/bin`, `~/.rustup`, node version managers (`~/.nvm`, `~/.volta`, `fnm`, `asdf`, `mise`), `~/.pyenv`, `~/.bun`, `~/.deno`, `~/go/bin`, `~/.local/bin`, pipx and uv;
- any other folder on your `PATH` that is under your home folder, as that folder alone, excluding folders that would expose Ryter’s private storage;
- your git identity (`~/.gitconfig` and `~/.config/git/config`).

A tool folder with a symbolic link anywhere below your home folder is left out, since a grant on a link is a grant on what it points at. If your `~/.npm` or `~/.cargo/registry` is a link to another disk, builds under the sandbox can't use that cache.

They can also write the tools' download caches (`~/.cargo/registry`, `~/.npm`, pip's, uv's, Go's and others), so a build that fetches a dependency works.

**Scratch space is open:** `/tmp` and `/var/tmp`, to read and write, under both profiles. Scripts and tools name `/tmp` outright, and with it shut they failed with "Permission denied".

**What stays shut:** the rest of your home folder, `~/.ssh`, the tools' saved logins (`~/.cargo/credentials.toml`, `~/.npmrc`, `~/.config/git/credentials`), and Ryter's keys. Ryter also closes its own process to the commands it runs, so a key held in its memory or its environment can't be read from `/proc`.

**Session access follows the session:** tools and command hooks can write only the active session’s notes and pages inside Ryter’s home. Other sessions, transcripts, spending records, metadata and approvals stay closed. New and resumed sessions get fresh scopes. Ryter’s own bookkeeping runs outside those scopes, so saving records still works. Automatic Git operations and approved project start/test/stop commands use the same profile.

The configured Ryter home must be outside the workspace and outside shared system/scratch directories. A home under `/tmp`, for example, would be exposed by the scratch grant and is refused under a profile. Linked session, page or skill storage is refused. Choose a private home outside those locations or use `off`.

Plans and decisions stored in the project follow the workspace’s access rights. Run-file approvals and lifecycle ownership are kept separately in Ryter’s home.

**Git metadata must be reachable too.** For sandboxed Git workflows, launch Ryter from the repository root. A nested project whose Git metadata is outside the granted workspace may not have Git checkpoints or review available; the filesystem profile does not grant parent repositories automatically.

**What a sandbox doesn't do** (`ryter doctor` says the same for the profile you are on):

- Separately configured outbound MCP servers run with their own permissions; this profile applies to Ryter’s built-in commands.

- **It doesn't limit the network.**
- **It does limit signals, on Linux 6.12 and later.** A sandboxed command may signal only processes inside the sandbox: what the model started, not Ryter, not your other programs. On an older kernel the rest of the sandbox holds and this part is simply absent; `ryter bench` says so at its start, since it is what keeps a model from ending the guard around its processes.
- **It doesn't contain Docker.** A command that can reach the Docker socket can mount the whole machine. If that matters, don't give the account Docker access. `docker build` works under a profile (its lock folder, `~/.docker/buildx`, is writable; the registry logins beside it stay shut).
- **Rootless Podman can't run under it.** Podman keeps its state in your home folder and starts containers in a user namespace of its own, and a sandboxed command can do neither. Use Docker, or the `off` profile, for a project that needs Podman.
- **It needs Linux.** Elsewhere Ryter refuses to start with `workspace` or `read-only`, and it also refuses on a Linux kernel that can't enforce Landlock (whether WSL2's kernel can is untested; `ryter doctor` says). On a kernel older than 5.19 a profile works, but a file can't be moved from one folder to another under it, so some builds fail (`cargo` building a library, for one).
- **Some of Ryter's own features are off under it:** your every-project rules can't be changed, and pages aren't opened in a browser.


## Safety

- One gate: `decide(mode, tool, args)` → Allow / Ask / Deny. Every mode is offered the same tools; the gate decides what each may do with them.
- **Build:** edits, toolchains, scripts, inline code, the project's containers and ordinary git run without asking; deleting, discarding work in git, publishing and leaving the machine ask; `[permissions]` moves any of those, short of a refusal. `/yolo` answers every question yes.
- **Plan:** reading and read-only commands; it may write the project's memory files and its own notes, nothing else.
- Denied in every mode: `.env`, `*.pem`, `*credential*`, `~/.ssh`, Ryter credential files. An example file (`.env.example`, `.env.sample`) is not a secret. One exception: the build mode may **write** the project's own `.env` (or `.env.local`, `config/.env.production`, `local.env`) whole, or copy it from its example (`cp .env.example .env`), with your `Enter` each time, since a project that needs one can't run without it. The card shows what would be written; nothing reads it back, and an edit in place stays refused, as does every other mode. An approved plan, `a` and `--always-approve` don't cover it; headless refuses it.
- Shell commands are judged per segment (`a && b` is two commands). Privilege escalation and piping into a shell are denied. `git push` asks. What each mode may write is in [Modes](#modes). In the TUI a card shows the tool and its arguments: `⏎` allows this call, `n` denies, `⇧⏎` allows that kind of action for the rest of the session, `r` adds a durable rule in `/permissions` for a bash ask; destructive commands and writes outside the project are asked every time, with no answer for the session (see [Approving](#talking-to-ryter)). Headless, an ask is refused unless `--always-approve` or `--yolo` is set, and those two still stop at what [Modes](#modes) says they stop at.
- `ask_user` lets the model ask a question; the TUI shows it as a modal (number keys pick a choice, or type free text).
- `check_package` tells the plan mode a dependency's latest release and its known advisories, from its registry (crates.io, npm, PyPI, the Go module proxy) and OSV.dev: fixed public hosts, read-only, no key, on by default. The build mode is refused it and told who asks.
- `scout` sends one question to a read-only scout, for the plan and build modes; it reads under the asking mode's gate with the four read tools and no shell, and its reading stays out of the conversation. Several in one reply go out together. See [Modes](#modes).
- `[features] web` (on by default) offers `web_fetch` and `web_search` to the plan mode; the build mode is refused them and told who uses them. `web_fetch` refuses localhost, private, link-local and metadata addresses, and follows no redirect into them. `web_search` goes through the provider in `[search]` and nowhere else (see [Web search](#web-search)); without one it says what to set.
- Hooks can still deny after the policy allows.

Logs go to `~/.ryter/logs/ryter.log` once a log level is set (off by default since 0.68.0; see [Logs, crash files and bug reports](#logs-crash-files-and-bug-reports)). Project `.ryter/` overlays apply after `ryter trust`, or after the TUI “trust this project?” prompt.

## Project memory

A project can keep **why** on disk, not only in a conversation:

| File | Role |
| --- | --- |
| `ROADMAP.md` | Now / Next / Later / Done / Blocked. |
| `DECISIONS.md` | Decision records (chosen vs rejected, why, where). |
| `notes/*.md` | Notes kept beside them. |

When these files exist, the model **reads** them on every turn, and is told to update them as work changes and to add a short entry to `DECISIONS.md` when it makes a non-obvious decision. When you ask why something is a certain way, it should quote `DECISIONS.md` and open the files it names. Ryter doesn't create them: a project that has none gets none until you or the model writes one. The plan and build modes may write these files.

The prompt carries at most 48,000 bytes of them, shared out: a third each for the roadmap, the decisions and the notes, a file that needs less leaving the rest to the others. A roadmap that does not fit gives up its `## Done` section first, so Now, Next, Later and Blocked arrive whole; a note that does not fit is left out whole. What was cut is named at the end of the memory, so the model knows to `read` the file for the rest.

## JSON output

`ryter sessions`, `ryter spend` (with or without `--project`), `ryter models`, `ryter connections`, `ryter storage` and `ryter doctor` take `--json`: one JSON object on one line of stdout, for scripts and `jq`. These are not on a screen of their own: the TUI and the window show the same figures in their panels.

Every object has `"schema": 1`. Fields are only added under it; a field renamed or removed raises the number. Money is USD as a number, sizes are bytes, times are milliseconds since the Unix epoch, and what isn't known is `null` (a price never reads as `0`). Errors go to stderr with exit code 1, as without `--json`.

```sh
ryter sessions --json | jq -r '.sessions[0].id'          # the newest session here
ryter spend --project --json | jq .total_usd
ryter models openrouter --json | jq -r '.models[].id'
ryter doctor --json | jq -r '.checks[] | select(.status != "ok") | .name'
```

| Command | Fields |
| --- | --- |
| `sessions --json` | `cwd`; `sessions`: newest first, each `id`, `title`, `preview` (the title, or the first words you sent), `mode`, `auto`, `connection`, `model`, `created_ms`, `updated_ms`, `messages`, `spend_usd`, `spend_lower_bound` (some calls had no price or were cut off, so `spend_usd` is a floor) |
| `spend [<id>] --json` | `session`, `model`, `total_usd`, `lower_bound`; `calls`: oldest first, each `ts_ms`, `mode`, `connection`, `model`, `input_tokens`, `cached_tokens`, `cache_write_tokens`, `output_tokens`, `usd`, `host`, `incomplete`, `scout`, `forked`, and from 0.75.0 `call` (`turn`, `scout`, `btw` or `draft`), `ttft_ms`, `duration_ms`, `turn`, `tools`, `mcp_servers`, `cache_change`, `estimated`. Also from 0.75.0, the [spend review](#spend): `total`, `unpriced_calls`, `by_mode` (each row's `sub` holds its scout, `/btw` and draft rows), `by_connection`, `by_host`, `by_model`, `by_tool`, `by_mcp_server`, `by_turn`, `by_day`, `by_month` (each a list of rows: `name`, `calls`, `input_tokens`, `output_tokens`, `cached_tokens`, `cache_write_tokens`, `usd`, `unpriced`, `estimated`, `cache_hit_rate`, `median_ttft_ms`, `tokens_per_second`), and `last_cache_miss` (`reason`, `model`, `turn`, `ts_ms`, or `null`) |
| `spend --project --json` | `project`, `total_usd`, `this_month_usd`, `calls`, `unpriced_calls`, `lower_bound`, `sessions`, `by_mode`, `by_model`, `by_month` (`YYYY-MM`; each an object of name → USD) |
| `models [<connection>] --json` | `connection`; `models`: each `id`, `context_length`, `input_per_million`, `output_per_million`, `cached_per_million`, `cache_write_per_million` |
| `connections --json` | `default`; `connections`: each `name`, `kind`, `base_url`, `model`, `key_set` (whether a key is stored; the key itself never is), `default` |
| `storage --json` | `project`; `sessions` {`count`, `bytes`, `oldest_used_ms`}; `copies` {`count`, `bytes`}; `checkpoints` {`count`, `bytes`, `in_use`, `recent`, `working`, `unreached`}, or `null` outside a repository, with `no_checkpoints_because`; `all_projects` {`sessions`, `bytes`}; `cleanups`: each `key` (`unreachable`, `older`, `copies`), `days`, `label`, `sessions`, `checkpoints`, `copies`, `file_bytes`, `checkpoint_bytes`. It reads only, as `ryter storage` does |
| `doctor --json` | `failed`; `checks`: each `name`, `status` (`ok`, `warn`, `fail`), `detail`. The window's Doctor sheet reads this same object, where a row still being checked is `pending` |

`ryter -p … --json` is the other kind: a stream of events, one a line (see [Sessions](#sessions)).

## Sessions

If an interrupted append leaves a torn final record, resume keeps the valid history and reports the path of an exact backup. Complete or middle-of-file corruption stops resume for deliberate recovery. Recovered or inconsistent spending remains marked incomplete, and the total reads as a floor.

```
~/.ryter/sessions/<cwd-slug>/<id>/
  meta.json
  events.jsonl     # one JSON object a line, `kind` first: what the screen was shown
  transcript.jsonl # the conversation
  transcript.cut-<n>.jsonl # what a rewind cut from it, oldest first
  spend.jsonl
  notes/           # the plan mode's notes, and project.log: the output of a product run_project started
```

`events.jsonl` is the same stream `ryter -p --json` prints. A `turn_started` line carries the turn number, its mode and `at` (milliseconds since the Unix epoch); every `tool_call` carries its `turn` and `at`; and each permission card is an `asked` line beside the call that put it up: the card's title (`tool`), what it asked (`what`), whether it is asked every time (`strict`), the `answer` (`allow`, `always`, `deny`, or `none` when nobody answered) and `waited_ms`. So a session's asks can be counted from its log:

```sh
jq -r 'select(.kind=="asked") | "\(.turn)\t\(.answer)\t\(.what)"' events.jsonl
```

A session saved in crew mode, before it was removed, still opens: its conversation and its spend are there, and it carries on in build mode.

No SQLite. `ryter spend` uses the latest session for this directory.

### What persists where

| What | Where | Note |
|---|---|---|
| A session | `~/.ryter/sessions/<cwd-slug>/<id>/` | Above. Deleting a session removes this folder |
| Saved tool output | `out/<call id>.txt` (`-2`, `-3` … for a reused id) in the session's folder | A result too long for the model, kept whole for it to read by range. `/storage` counts it; deleting the session removes it |
| Exports | `~/.ryter/exports/<id>-<time>.md` or `.json`, and `spend-<id>-<time>.csv` | Written when you export from a screen; readable by you alone, and yours to delete. A session's export may hold what tool output printed; a spend CSV holds figures only |
| Recovery copies | `<log>.jsonl.recovery-<id>.bak`, beside the log | The whole log as it was, kept when resume repairs a torn final record. Yours to delete; `/storage` removes them too |
| Project spend | `~/.ryter/projects/<project>.json` | A running total of the sessions' `spend.jsonl`, which stay the truth: a missing or wrong total is rebuilt from them |
| Checkpoints | `refs/ryter/undo/` in the project's own Git repository | What `/undo` and `/redo` restore from. Nothing prunes them on its own, and deleting a session leaves them: `/storage` removes the ones no session can reach |
| Your settings | `~/.ryter/config.toml`, `settings.toml`, `routing.toml`, `models.toml` | `/settings`, `/provider`, `/models` and `/spend` write the last three, and never `config.toml` |
| Keys | `~/.ryter/keys/` | Mode 0600 |
| Approvals | `~/.ryter/run-approved.toml`, `browser-approved.toml`, `trusted.json` | What you approved, by project |
| The project's own | `.ryter/run.toml`, `plan.md`, `plans/`, `decisions.md` (and `audit.md`, `audits/` from before 0.56.2) | In the project, yours to commit or ignore |
| Caches | `~/.ryter/cache/`, `prices.json` | Fetched again when they are gone |
| Logs and crash files | `~/.ryter/logs/` | Off until a log level is set; at most 5 files of 2 MB and 20 crash files. See [Logs, crash files and bug reports](#logs-crash-files-and-bug-reports) |
| Bug reports | `~/.ryter/bug-reports/` (or the folder you typed) | Written only when you ask; yours to send or delete |

**How big, how old, and a cleanup.** `/storage` (alias `/cleanup`) shows what Ryter keeps for this project: its sessions (the folder you started in and those under it) with their size and the oldest last use, any recovery copies, and the checkpoints with the space only they hold in Git. The checkpoints are counted by what keeps them:

- **a session reaches it:** a session in this Ryter home names its commit, for `/undo`, `/redo` or "last turn". Every session counts, not only this project's, so another folder of the same repository (a linked worktree) keeps what it names;
- **made in the last day:** another Ryter may be in the middle of a turn whose checkpoint only it knows;
- **working:** `review` and `now`, rewritten on every `/changes` and `/redo`;
- **no session reaches it:** left by a deleted session, by an audit from before 0.56.2, or older than the 50 a session keeps for `/undo`. Nothing in Ryter can restore from these.

Under the figures are three cleanups: the checkpoints no session reaches; the sessions unused for a number of days (`←` `→` choose 7, 30, 90 or 180), with the checkpoints only they reach; and the recovery copies. Nothing is removed until you have seen it. `Enter` on one shows what goes, what you lose with it (a session's conversation, `/resume` of it, and `/undo` or `/redo` of what it changed), what stays, and the question: `Enter` cleans up, `n` keeps. The open session is never part of it, and neither is a pinned session, however old: the preview says how many pinned sessions stay. The yes reads everything again first, and leaves what changed since the preview: a session used or pinned since, a checkpoint a session has come to name or that moved, a copy that changed. The panel and the chat say what was removed and what was left.

Only refs under `refs/ryter/undo/` are ever removed, and only direct ones: a symbolic ref there is not Ryter's and is left, and a delete never follows one to what it names. Your branches, tags, stashes and commits are not touched, and Ryter does not run `git gc`, which would also prune what you left dangling. Git gives the space back when it next collects garbage; the preview says about how much (Git 2.38 or later can say). The project's spend total keeps what a removed session cost. It is rebuilt from the sessions' logs only when one is found rewritten, and a rebuild counts only the sessions that are left, so what removed ones cost drops out of it then. `ryter storage` prints the same figures and what each cleanup would remove, and removes nothing.

**What 1.0 writes, 1.x reads.** Sessions, the spend records, `config.toml`, `settings.toml`, `routing.toml`, `models.toml`, `.ryter/run.toml` and `.ryter/plan.md` carry a schema number: `schema = 1`, `"schema": 1`, or a comment on the plan's last line. A file with no number reads as schema 1, so what you have from before the number works as it did. Ryter never adds the number to a `run.toml` you have: your approval is of the file's exact text, so it would ask you again. From 1.0 a change to these is an addition, and a renamed field reads both names, so every 1.x release reads what an earlier one wrote. The other files in `~/.ryter` carry no number.

A session that holds an image or a PDF is marked schema 2 (0.70.0), from the moment the first one is sent: a Ryter before 0.70.0 refuses it rather than save it again without them. A session with none stays schema 1, and so does every other file, so going back to 0.69 leaves them readable.

A file with a higher number than this Ryter knows stops it, says so, and is left as it was: saving a newer file with an older Ryter would drop what it can't read. `ryter update` works whatever these files say.

## Exit codes

| Code | Meaning |
| --- | --- |
| 0 | ok; for `ryter -p`, the turn completed |
| 1 | error (including not a tty without `-p`) |
| 4 | `ryter -p`: the turn used every round it may (`--rounds`, `[limits] rounds`) |
| 5 | `ryter -p`: stuck: the model made the same call with the same result again and again, or auto mode stopped a turn that went nowhere |
| 6 | `ryter -p`: cut off: the reply hit the model's output limit three times in a row |
| 7 | `ryter -p`: cancelled (Ctrl+C, or SIGINT from a script) |
| 8 | `ryter -p`: the run needed a person's yes and nobody was there to give it (an ask of the gate, a write outside the project, the project's `.env`, a command as root, a mode switch, a run file, a change to your rules, the browser, `ask_user`) |
| 9 | `ryter -p --output-schema`: the answer did not match the schema, after one retry |

Which one, when several apply: a cancel is 7; otherwise anything that went unanswered is 8, since it is the likeliest reason the work isn't done, even if the model finished after it; otherwise how the turn stopped (4, 5, 6, or 0); and a completed turn whose answer failed its schema is 9. With `--json`, the closing `result` record says the same as `reason` and `exit_code`.

Exit code `3` (a spend budget reached) went with the spend limits in 0.56.2, and stays unused, so a script that still reads it can't mistake a new meaning. None of the codes is about money.

## Repeatable acceptance checks

From a source checkout, `cargo test --workspace` includes a complete simulated
plan → build flow with approval, resume, undo/redo and commit
receipts. After building the CLI, `python3 scripts/acceptance.py` checks real CLI
processes against an isolated loopback provider, including spending, interrupted
streams, recovery and permission refusals. These checks spend no provider credit.

`python3 bench/run.py --mode simulated` exercises every benchmark
fixture. See [the benchmark guide](../bench/README.md) for reference validation,
false-pass controls, saved reports and explicitly budgeted live runs.

For headless runs, explicit `--model` or `--connection` flags override saved
mode-specific routes for that run. They do not rewrite those saved mode defaults.

## Dependency maintenance

`cargo deny --locked check advisories licenses sources` checks the shipped targets using `deny.toml` (cargo-deny 0.20.2). CI runs this on a free public Linux runner. The lockfile no longer uses the yanked `yoke-derive` release, and syntax highlighting no longer enables the unused YAML/plist loaders.

One maintenance advisory remains acknowledged in the configuration: `bincode` through syntect’s bundled syntax assets. It is an unmaintained-dependency notice, not a vulnerability exception. New vulnerability advisories fail the check. Replacing it requires an upstream serialization change.

The license policy checks declared licenses and source registries. Release archives include a `third-party` folder with corresponding crate-source links and available license/copyright notices, generated by `python3 scripts/license_bundle.py OUTPUT`. The `option-ext` MPL-2.0 allowance is specific to that unmodified transitive dependency.
