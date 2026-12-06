# The screenshots

The README's pictures, and the scripts beside them that make them:

| File | What it shows | Made by |
| --- | --- | --- |
| `auto.png` | the TUI after an auto turn: the plan taken, the edit and the new test, the reply | `stage.py` |
| `plan.png` | the TUI in plan mode, a plan waiting in its panel | `stage.py` |
| `window.png` | the window after the same auto turn, dark theme | `stage_gui.py` |
| `window-plan.png` | the window with the same plan waiting, light theme | `stage_gui.py` |

```sh
cargo build -p ryter-cli -p ryter-gui
python3 docs/screenshots/stage.py       # the TUI's two
python3 docs/screenshots/stage_gui.py   # the window's two
```

They are staged, not taken from a paid session. Both scripts give the real programs the same small Express project and the same scripted session, served by `scripts/simulated_provider.py`, with one connection pointed at it and a model of its own for the plan mode. A new session opens in auto, the default: it reads two files, presents a plan that auto takes, edits the route, writes a test file and replies. Then `/plan` and a second request leave a plan waiting for an answer.

- **The TUI** runs in a private tmux server at 152×40. Each screen is captured with `tmux capture-pane -e`, each cell drawn at a fixed width in JetBrains Mono at 16 px, and rendered by headless Chromium.
- **The window** is a debug build of `ryter-gui` (only that has the `RYTER_GUI_DRIVE` hook, which presses the page's buttons) inside a virtual KWin at 1440×900 of its own, so nothing opens on your desktop. `spectacle` takes each shot of that virtual screen, and a shot of any other size is refused. It needs `kwin_wayland`, `dbus-run-session` and `spectacle`.

The model names are the ones the config names; the replies are the script's, not those models'. The user name is set to `you`. `--out DIR` writes the PNGs somewhere else, for a look before replacing these. Retake them when the screen or the window changes.
