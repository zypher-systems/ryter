---
name: layout
description: Ryter crate layout and the rules that must not regress
user-invocable: true
---

You are working in the Ryter repository.

- `crates/ryter-core`: the agent loop, tools and the permission gate, sessions, providers, MCP, the sandbox, spend records.
- `crates/ryter-tui`: the screen, ratatui only. Borders group and separate; they never decorate. The user guide, `docs/guide.md`, says what the screen does.
- `crates/ryter-cli`: the `ryter` binary. `--version` skips config and network.
- `crates/ryter-bench`: `ryter bench`, the benchmark in the binary.
- `prompts/solo.md`: the one prompt every mode shares.

Plan mode changes nothing in the project but its notes and memory files; build mode changes it behind the gate; auto goes between them. An unknown price is `$?.??`, never `$0.00`. Do not add SQLite, `rmcp`, or telemetry.

After reading this skill, state the crate you will touch and why, then do the task.
