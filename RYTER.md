# Ryter (this repository)

Instructions for Ryter (and any other coding agent) working **in this repo**.

## Product

Ryter is a Linux-first BYOK terminal coding harness. One model works in the user's project, in one conversation, wearing one of four **modes**: plan and build, then the specialists audit and scribe. Each mode can run on its own model. The review mode was renamed to audit (`DECISIONS.md`, 2026-10-03); `/review` still runs an audit. The test mode was removed the same day; `run_project` is how the build and audit modes start and try the product. There is no crew mode: it was removed (`DECISIONS.md`, 2026-10-01), and nothing should bring back a lead, a task queue, worktrees, or the commands `/crew`, `/crews`, `/solo`, `/agents` and `/auditor` without the user deciding so. Do not mention or copy Conn.

## Layout

```
crates/ryter-core/     types, config, providers, tools, session, the permission gate, MCP
crates/ryter-tui/      ratatui TUI only
crates/ryter-cli/      clap binary `ryter`
prompts/               the one prompt every mode shares (include_str'd)
docs/guide.md          user guide
config.example.toml    shipped config shape
```

Edition 2024, MSRV 1.88, Apache-2.0. `#![forbid(unsafe_code)]`.

## Non-negotiables

- The permission gate enforces the mode: plan and audit do not edit source; the scribe writes documentation only (`.md`, `.txt` and their kind); plan, build and scribe may write project memory (`ROADMAP.md`, `DECISIONS.md`, `notes/`); the build mode runs the work and asks for what no checkpoint undoes (deleting, discarding git work, publishing, writing outside the project). Tests assert this.
- Spend: unknown rates are `$?.??`, never a fake `$0.00`. No spend limits: cost is tracked and shown on `/spend` and the `$` drawer, never on the main screen, and nothing stops or asks on cost.
- SpaceXSI (`https://api.x.ai/v1`, Responses, `XAI_API_KEY`, `grok-4.6`), OpenRouter, Anthropic (Messages, `ANTHROPIC_API_KEY`, `claude-opus-5-5`) and OpenAI (Responses, `OPENAI_API_KEY`, `gpt-6.1-sol`) are built-in equals. `spacexai`, the former name, still loads as `spacexsi`.
- `ryter --version` must not open config, keyring, or the network.
- TUI chrome is structural — borders group and separate, they never decorate. Panels are bordered; the base layout uses hairline rules. Golden snapshots under `crates/ryter-tui/snapshots/` are the contract; regenerate with `UPDATE_SNAPSHOTS=1` only when the change is intended.
- Every mode shares one system prompt and one tool list, so a mode switch keeps the provider's prompt cache. The mode is a note on each message.
- `ROADMAP.md` and `DECISIONS.md` are required project memory. Update them as work changes. Decisions are the *why* (including obscure risks); the code is the *what*. Do not invent a why when a decision is recorded.
- Nothing is committed unless the user commits it. An audit's verdict holds only for the files it read; the commit receipt says so.
- MCP is a small JSON-RPC 2.0 stdio subset in-tree. Do not add the `rmcp` crate.
- Landlock non-off profiles fail closed. Do not silently no-op a requested sandbox.

## How to verify

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all -- --check
cargo run -p ryter-cli -- --version
```

Do not add SQLite, telemetry, or a hosted proxy that holds user keys.

## Style

Match the crate you are in: short `///` docs on public items, table-driven tests, `Error::Config` / `Error::Io` for recoverable failures. Keep PRs inside the three-crate layout.
