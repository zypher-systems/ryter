#!/usr/bin/env python3
"""Stage the README's screenshots of the TUI: python3 docs/screenshots/stage.py [--binary PATH].

The real binary runs in a private tmux server at 152x40 against the offline
provider in scripts/simulated_provider.py: a small Express project, a model
of its own for each mode, and a scripted session. A new session opens in
auto: it reads, presents a plan that auto takes, builds and replies
(auto.png); then, in plan mode, a second plan waits in its panel
(plan.png). Each screen is captured with its colours
(`tmux capture-pane -e`), drawn cell by cell in JetBrains Mono, and rendered
to PNG by headless Chromium. Nothing is sent anywhere; no key is used.
stage_gui.py stages the same session in the window.

Retake them whenever the screen changes.
"""
import argparse
import html
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
sys.path.insert(0, str(ROOT / 'scripts'))
from simulated_provider import Fixture, Provider, reply  # noqa: E402

COLS, ROWS = 152, 40
CELL_W, CELL_H = 9.6, 21.5
PAD = 4
FG, BG = '#c8ccd4', '#16171d'

PLAN_MODEL, BUILD_MODEL = 'claude-opus-5.5', 'deepseek-pro-latest'

SERVER_JS = """const express = require('express');
const { records } = require('./db');

const app = express();

app.get('/search', (req, res) => {
  res.json(records);
});

module.exports = app;
"""

PLAN_MD = """## Goal

`GET /search?q=` returns only the records whose name contains `q`.

## Steps

1. Filter the search route on `q`, ignoring case
2. Test the filter and the empty query
3. Run the suite

## Files

- `app/server.js`
- `test/search.test.js` (new)

## Risks

An empty `q` must still return every record.

## How to verify

`npm test`
"""

PAGING_MD = """## Goal

`GET /search` returns at most `limit` records from `offset`, and says how many there are in all.

## Steps

1. Read `limit` (default 20, at most 100) and `offset` (default 0)
2. Return `{ total, records }` instead of the bare list
3. Update the two tests and add one for each bound

## Files

- `app/server.js`
- `test/search.test.js`

## Risks

The response's shape changes: anything reading the bare list breaks.

## How to verify

`npm test`, then `curl 'localhost:3000/search?limit=1'`
"""

STEPS = ['Filter the search route on q', 'Test the filter and the empty query', 'Run the suite']


def todos(done):
    return {'todos': [{'content': s, 'status': 'completed' if i < done else
                       ('in_progress' if i == done else 'pending')} for i, s in enumerate(STEPS)]}


TEST_JS = ("const request = require('supertest');\nconst app = require('../app/server');\n\n"
           "test('filters on q', async () => {\n  const res = await request(app).get('/search?q=ada');\n"
           "  expect(res.body.map((r) => r.name)).toEqual(['Ada Lovelace']);\n});\n\n"
           "test('an empty q returns everything', async () => {\n"
           "  const res = await request(app).get('/search');\n  expect(res.body).toHaveLength(3);\n});\n")

FIRST = 'add a ?q= filter to the search route, and test it'
SECOND = 'plan paging for the search route next'

# One auto turn: a read, a plan that auto takes on its own, the build, the
# reply. Then, in plan mode, a second plan left waiting in its panel.
SCRIPT = [
    reply('I will read the route and the data first.',
          [('read_file', {'paths': ['app/server.js', 'app/db.js']})]),
    reply('', [('present_plan', {'title': 'Search filter', 'plan': PLAN_MD})]),
    reply('', [
        ('todo_write', todos(0)),
        ('search_replace', {'path': 'app/server.js',
                            'old_string': "  res.json(records);\n",
                            'new_string': "  const q = (req.query.q || '').toLowerCase();\n"
                                          "  res.json(q ? records.filter((r) => r.name.toLowerCase().includes(q)) : records);\n"}),
        ('write', {'path': 'test/search.test.js', 'content': TEST_JS}),
        ('todo_write', todos(2)),
    ]),
    reply('', [('todo_write', todos(3))]),
    reply('`/search` now filters on `q`, case-insensitively, and an empty `q` returns every record. '
          'Two tests cover both in `test/search.test.js`.'),
    reply('', [('present_plan', {'title': 'Search paging', 'plan': PAGING_MD})]),
]


def palette():
    """The xterm 256-colour palette."""
    base = ['#000000', '#cd0000', '#00cd00', '#cdcd00', '#0000ee', '#cd00cd', '#00cdcd', '#e5e5e5',
            '#7f7f7f', '#ff0000', '#00ff00', '#ffff00', '#5c5cff', '#ff00ff', '#00ffff', '#ffffff']
    steps = [0, 95, 135, 175, 215, 255]
    cube = [f'#{steps[r]:02x}{steps[g]:02x}{steps[b]:02x}'
            for r in range(6) for g in range(6) for b in range(6)]
    grey = [f'#{8 + 10 * i:02x}{8 + 10 * i:02x}{8 + 10 * i:02x}' for i in range(24)]
    return base + cube + grey


PALETTE = palette()


def to_html(captured):
    """A captured pane, its SGR colours read, as one fixed grid of cells."""
    rows = []
    for line in captured.split('\n')[:ROWS]:
        st = {'fg': None, 'bg': None, 'bold': False, 'dim': False, 'italic': False,
              'under': False, 'rev': False}
        cells = []
        i = 0
        while i < len(line):
            c = line[i]
            if c == '\x1b' and line[i + 1:i + 2] == '[':
                j = i + 2
                while j < len(line) and not line[j].isalpha():
                    j += 1
                if line[j:j + 1] == 'm':
                    sgr(st, line[i + 2:j])
                i = j + 1
                continue
            cells.append((c, dict(st)))
            i += 1
        cells += [(' ', {'fg': None, 'bg': None, 'bold': False, 'dim': False, 'italic': False,
                         'under': False, 'rev': False})] * (COLS - len(cells))
        rows.append(cells[:COLS])
    out = []
    for cells in rows:
        spans = []
        for c, s in cells:
            fg, bg = s['fg'] or FG, s['bg'] or BG
            if s['rev']:
                fg, bg = bg, fg
            css = [f'color:{fg}', f'background:{bg}']
            if s['bold']:
                css.append('font-weight:700')
            if s['dim']:
                css.append('opacity:.6')
            if s['italic']:
                css.append('font-style:italic')
            if s['under']:
                css.append('text-decoration:underline')
            spans.append(f'<span style="{";".join(css)}">{html.escape(c)}</span>')
        out.append('<div>' + ''.join(spans) + '</div>')
    w, h = round(COLS * CELL_W + 2 * PAD), round(ROWS * CELL_H + 2 * PAD)
    page = f"""<!doctype html><meta charset="utf-8"><style>
html,body{{margin:0;background:{BG}}}
#t{{padding:{PAD}px;font:16px/{CELL_H}px 'JetBrains Mono',monospace;white-space:pre}}
#t div{{height:{CELL_H}px}}
#t span{{display:inline-block;width:{CELL_W}px;height:{CELL_H}px;overflow:visible;vertical-align:top}}
</style><div id="t">{''.join(out)}</div>"""
    return page, w, h


def sgr(st, params):
    codes = [int(p) if p.isdigit() else 0 for p in (params.split(';') if params else ['0'])]
    k = 0
    while k < len(codes):
        c = codes[k]
        if c == 0:
            st.update(fg=None, bg=None, bold=False, dim=False, italic=False, under=False, rev=False)
        elif c == 1:
            st['bold'] = True
        elif c == 2:
            st['dim'] = True
        elif c == 3:
            st['italic'] = True
        elif c == 4:
            st['under'] = True
        elif c == 7:
            st['rev'] = True
        elif c == 22:
            st['bold'] = st['dim'] = False
        elif c == 23:
            st['italic'] = False
        elif c == 24:
            st['under'] = False
        elif c == 27:
            st['rev'] = False
        elif c in (38, 48):
            key = 'fg' if c == 38 else 'bg'
            if codes[k + 1:k + 2] == [5]:
                st[key] = PALETTE[codes[k + 2]]
                k += 2
            elif codes[k + 1:k + 2] == [2]:
                r, g, b = codes[k + 2:k + 5]
                st[key] = f'#{r:02x}{g:02x}{b:02x}'
                k += 4
        elif c == 39:
            st['fg'] = None
        elif c == 49:
            st['bg'] = None
        elif 30 <= c <= 37:
            st['fg'] = PALETTE[c - 30]
        elif 40 <= c <= 47:
            st['bg'] = PALETTE[c - 40]
        elif 90 <= c <= 97:
            st['fg'] = PALETTE[c - 90 + 8]
        elif 100 <= c <= 107:
            st['bg'] = PALETTE[c - 100 + 8]
        k += 1


def shoot(tmux, name, browser, work, outdir):
    captured = subprocess.run(tmux + ['capture-pane', '-e', '-p', '-t', 't'],
                              capture_output=True, text=True, check=True).stdout
    page, w, h = to_html(captured)
    src = work / f'{name}.html'
    src.write_text(page)
    out = outdir / f'{name}.png'
    # --no-sandbox: it renders this script's own page, nothing from outside,
    # and Chromium's sandbox will not start inside some sandboxes.
    subprocess.run([browser, '--headless=new', '--disable-gpu', '--no-sandbox', '--hide-scrollbars',
                    f'--user-data-dir={work / "chromium"}', f'--window-size={w},{h}',
                    f'--screenshot={out}', src.as_uri()],
                   check=True, capture_output=True, timeout=60,
                   # Its own sockets go under TMPDIR, and a long one aborts it.
                   env={k: v for k, v in os.environ.items() if k != 'TMPDIR'})
    print(out)


def stage(work, binary, extra=''):
    """The offline provider with the script queued, and the project: (provider, fixture)."""
    provider = Provider()
    script = list(SCRIPT)

    class Replies(list):
        def __bool__(self):
            return True

        def popleft(self):
            return script.pop(0) if script else reply('Done.')

    provider.responses = Replies()
    models = {'data': [{'id': m, 'context_length': 200000, 'supported_parameters': ['tools']}
                       for m in (PLAN_MODEL, BUILD_MODEL)]}

    def do_GET(handler):
        body = json.dumps(models).encode()
        handler.send_response(200)
        handler.send_header('Content-Type', 'application/json')
        handler.send_header('Content-Length', str(len(body)))
        handler.end_headers()
        handler.wfile.write(body)

    provider.server.RequestHandlerClass.do_GET = do_GET
    fx = Fixture(work, binary, provider)
    prices = ''.join(f'[pricing."{m}"]\ninput_per_million = {i}\noutput_per_million = {o}\n'
                     for m, i, o in ((PLAN_MODEL, 5.0, 25.0), (BUILD_MODEL, 0.5, 2.0)))
    fx.base = fx.base.replace('default_model = "fixture-model"', f'default_model = "{BUILD_MODEL}"')
    fx.base = fx.base.replace('[orchestrator]\nmodel = "fixture-model"', f'[orchestrator]\nmodel = "{BUILD_MODEL}"')
    fx.configure(f'{prices}[modes.plan]\nconnection = "fixture"\nmodel = "{PLAN_MODEL}"\n'
                 f'[ui]\nusername = "you"\n[mcp]\ninbound = false\n{extra}')
    proj = fx.project
    (proj / 'app').mkdir()
    (proj / 'app' / 'server.js').write_text(SERVER_JS)
    (proj / 'app' / 'db.js').write_text(
        "exports.records = [\n  { name: 'Ada Lovelace' },\n  { name: 'Alan Turing' },\n"
        "  { name: 'Grace Hopper' },\n];\n")
    (proj / 'package.json').write_text(json.dumps(
        {'name': 'search-api', 'scripts': {'test': 'jest'},
         'dependencies': {'express': '^5.1.0'}, 'devDependencies': {'jest': '^30.0.0', 'supertest': '^7.1.0'}},
        indent=2) + '\n')
    git = ['git', '-c', 'user.name=you', '-c', 'user.email=you@example.com']
    subprocess.run(git + ['init', '-q', '-b', 'main'], cwd=proj, check=True)
    subprocess.run(git + ['add', '-A'], cwd=proj, check=True)
    subprocess.run(git + ['commit', '-q', '-m', 'Search API'], cwd=proj, check=True)
    return provider, fx


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--binary', default=str(ROOT / 'target' / 'debug' / 'ryter'))
    ap.add_argument('--browser', default=shutil.which('chromium-browser') or shutil.which('chromium'))
    ap.add_argument('--out', default=str(HERE), help='where the PNGs go (default: beside this script)')
    args = ap.parse_args()
    out = Path(args.out)
    out.mkdir(parents=True, exist_ok=True)
    if not args.browser:
        sys.exit('no chromium found: pass --browser')
    work = Path(tempfile.mkdtemp(prefix='ryter-shots-'))
    tmux = ['tmux', '-L', f'ryter-shots-{os.getpid()}']
    provider, fx = stage(work, args.binary)
    try:
        proj = fx.project
        env = dict(fx.env, TERM='xterm-256color', COLORTERM='truecolor')
        cmd = ['env', '-i'] + [f'{k}={v}' for k, v in env.items()] + [str(fx.binary)]
        subprocess.run(tmux + ['new-session', '-d', '-s', 't', '-x', str(COLS), '-y', str(ROWS),
                               '-c', str(proj)] + cmd, check=True)
        time.sleep(3)
        keys = lambda *k: subprocess.run(tmux + ['send-keys', '-t', 't'] + list(k), check=True)
        screen = lambda: subprocess.run(tmux + ['capture-pane', '-p', '-t', 't'],
                                        capture_output=True, text=True).stdout

        def typed(s):
            subprocess.run(tmux + ['send-keys', '-t', 't', '-l', s], check=True)
            time.sleep(0.8)
            if s not in screen():
                sys.exit(f'the prompt never took {s!r}')

        # A new session opens in auto, the default.
        typed(FIRST)
        keys('Enter')
        time.sleep(6)
        shoot(tmux, 'auto', args.browser, work, out)
        typed('/plan')
        keys('Enter')
        time.sleep(1)
        typed(SECOND)
        keys('Enter')
        time.sleep(3)
        shoot(tmux, 'plan', args.browser, work, out)
        print('models asked:', ' '.join(r.get('model', '?') for r in provider.requests))
    finally:
        subprocess.run(tmux + ['kill-server'], capture_output=True)
        provider.__exit__(None, None, None)
        shutil.rmtree(work, ignore_errors=True)


if __name__ == '__main__':
    main()
