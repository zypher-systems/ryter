# The screenshots

`build.png` and `plan.png` are the README's pictures of the screen. `stage.py`, beside them, makes them:

```sh
cargo build && python3 docs/screenshots/stage.py
```

They are staged, not taken from a paid session. The real binary runs in a private tmux server at 152×40 against `scripts/simulated_provider.py`, with one connection pointed at it and a model of its own for the plan mode, in a small Express project with a plan on record. The build turn's calls (a todo list, a read of two files, an edit, a new test file) and its reply are scripted. Each screen is captured with `tmux capture-pane -e`, each cell drawn at a fixed width in JetBrains Mono at 16 px, and rendered by headless Chromium.

The model names on the rail are the ones the config names; the replies are the script's, not those models'. The user name is set to `you`. Retake them when the screen changes.
