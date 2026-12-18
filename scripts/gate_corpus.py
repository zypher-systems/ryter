#!/usr/bin/env python3
"""Draft the gate replay corpus (#133) from your own Ryter sessions.

Reads every session's `events.jsonl` under Ryter's home (`~/.ryter/sessions`,
or `--sessions`), and writes the shell commands the model ran, one JSON line
each, to `crates/ryter-core/tests/fixtures/gate-replay/commands.jsonl` (or
`--out`):

    {"command": "cargo test", "role": "build", "asked": false, "expect": "free"}

Only commands are kept, never what a tool read or wrote. In each command:

- the project's folder is `/work/p1`, `/work/p2`… (one per project), your
  home folder `/home/user`, your login name and each `--name` word `user`,
  and an email address `user@example.com`;
- a value that looks like a key or a token, the value of a variable named
  like one (`API_KEY=…`), an `Authorization:`, `Bearer` or other key,
  token or cookie header's value, `-u user:pass` (attached too),
  `mysql -pSECRET`, and a credential given as its own word (`--password
  …`, `--token=…`) are `REDACTED`;
- the body of a here-document (`cat <<EOF … EOF`), which is a file's text,
  is one line, `(body left out)`.

`asked` says whether Ryter asked you about the command when it ran, and
`expect` starts as `ask` where it did and `free` where it did not. Read the
file before it goes anywhere: change `expect` to `free` for a question you
did not want (a normal build should ask for nothing), to `ask` for a
command that ran unasked and should not have, and delete any line you would
rather not keep. `cargo test -p ryter-core gate_replay` then replays it
through the gate and names every command that disagrees.

Nothing is sent anywhere; the file is written where you say and nowhere else.
"""

import argparse
import json
import os
from pathlib import Path
import re
import sys

ROOT = Path(__file__).resolve().parents[1]
DEFAULT_OUT = ROOT / 'crates/ryter-core/tests/fixtures/gate-replay/commands.jsonl'

KEYLIKE = re.compile(
    r'(sk-[A-Za-z0-9_-]{12,}|xai-[A-Za-z0-9_-]{12,}|gh[pousr]_[A-Za-z0-9]{20,}'
    r'|github_pat_[A-Za-z0-9_]{20,}|AKIA[0-9A-Z]{16}|eyJ[A-Za-z0-9_-]{16,}\.[A-Za-z0-9_.-]+'
    r'|ryt_[A-Za-z0-9_-]{12,}|\b[A-Fa-f0-9]{32,}\b)'
)
SECRET_VAR = re.compile(
    r'\b([A-Za-z_][A-Za-z0-9_]*(?:KEY|TOKEN|SECRET|PASSWORD|PASSWD|PASS|CREDENTIALS?))'
    r'=("[^"]*"|\'[^\']*\'|\S+)',
    re.IGNORECASE,
)
URL_CREDS = re.compile(r'(\b[a-z][a-z0-9+.-]*://)[^/\s:@]+:[^/\s@]+@', re.IGNORECASE)
# An HTTP header's credentials: `Authorization: Bearer …`, `Basic …`, and a
# bare `Bearer …` anywhere.
AUTH_HEADER = re.compile(
    r'\b((?:proxy-)?authorization:\s*(?:bearer|basic|token|digest)?\s*)[^\s\'"]+'
    r'|\b(bearer\s+)[A-Za-z0-9._~+/=-]{8,}',
    re.IGNORECASE,
)
# `-u user:pass`, `-uuser:pass`, `--user=user:pass` (curl and the like).
USER_PASS = re.compile(r'(\s(?:-u|--user)(?:\s+|=)?([\'"]?))[^\s:\'"]+:[^\s\'"]+(\2)')
# Any other header that carries a credential: `X-Api-Key: …`,
# `Private-Token: …`, `Cookie: …`. Only a header's shape counts: inside a
# `-H '…'`/`--header "…"` argument, where the whole value to its closing
# quote goes (every cookie of a `Cookie: a=1; b=2` with it), or a name, a
# colon and a space. `docker pull keycloak:21` and `git push origin
# token-fix:main` are not headers.
KEY_HEADER_ARG = re.compile(
    r'((?:-H|--header)(?:\s+|=)([\'"])[\w-]*(?:key|token|secret|cookie|session)[\w-]*:\s*)'
    r'[^\'"\n]+(?=\2)',
    re.IGNORECASE,
)
# The same unquoted: `-H X-Api-Key:abc`, `--header=Cookie:sid=1`.
KEY_HEADER_ARG_BARE = re.compile(
    r'((?:-H|--header)(?:\s+|=)[\w-]*(?:key|token|secret|cookie|session)[\w-]*:)'
    r'(?!REDACTED)[^\s\'";|&]+',
    re.IGNORECASE,
)
# A header named as one with no space after its colon, as httpie takes it
# (`X-API-Key:abc`, `Private-Token:glpat-…`, `Cookie:sid=1`): a hyphenated
# name whose last part says credential, or `Cookie`/`ApiKey` alone. A
# word before the colon that is not a header's name (`keycloak:21`,
# `token-fix:main`, `secret:mine`) stays.
KEY_HEADER_NAMED = re.compile(
    r'(?<![\w/.:-])((?:(?:[A-Za-z0-9]+-)+(?:api-?key|key|token|secret|cookie|session(?:-?id)?)'
    r'|cookie|x-?api-?key|api-?key):)(?!REDACTED)[^\s\'";|&]+',
    re.IGNORECASE,
)
KEY_HEADER = re.compile(
    r'\b([\w-]*(?:key|token|secret|cookie|session)[\w-]*:\s+)'
    r'(?!REDACTED)[^\s\'";|&]+(?:;\s*[^\s\'";|&=]+=[^\s\'";|&]*)*',
    re.IGNORECASE,
)
# MySQL's password glued to its flag: `mysql -pSECRET`, in the same simple
# command, up to a shell separator (`&&`, `;`, `|`).
MYSQL_PASS = re.compile(r'(\b(?:mysql|mysqldump|mysqladmin|mariadb)\b[^\n;&|]*?\s-p)([^\s;&|]+)')
# A credential passed as its own word: `--password VALUE`, `--token=VALUE`.
SECRET_FLAG = re.compile(
    r'(--(?:[a-z0-9]+-)*(?:password|passwd|pass|token|secret|api-?key|key|auth|credentials?)'
    r'(?:\s+|=))("[^"]*"|\'[^\']*\'|[^\s-][^\s]*)',
    re.IGNORECASE,
)
EMAIL = re.compile(r'\b[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}\b')
HEREDOC = re.compile(r'<<-?\s*([\'"]?)([A-Za-z_][A-Za-z0-9_]*)\1')


def strip_heredocs(command):
    """Each here-document's body as one line; the line that opens it and its
    terminator are kept, so the gate still sees where the text goes."""
    lines = command.split('\n')
    out = []
    i = 0
    while i < len(lines):
        line = lines[i]
        out.append(line)
        i += 1
        ends = [m.group(2) for m in HEREDOC.finditer(line)]
        for word in ends:
            body = False
            while i < len(lines) and lines[i].strip() != word:
                body = True
                i += 1
            if body:
                out.append('(body left out)')
            if i < len(lines):
                out.append(lines[i])
                i += 1
    return '\n'.join(out)


class Redactor:
    def __init__(self, home, names):
        self.home = str(home).rstrip('/')
        self.names = [n for n in names if n and len(n) >= 3]
        self.projects = {}

    def project(self, cwd):
        cwd = str(cwd).rstrip('/')
        if cwd and cwd not in self.projects:
            self.projects[cwd] = f'/work/p{len(self.projects) + 1}'
        return self.projects.get(cwd)

    def __call__(self, command, cwd):
        text = strip_heredocs(command)
        text = URL_CREDS.sub(r'\1REDACTED@', text)
        text = AUTH_HEADER.sub(lambda m: (m.group(1) or m.group(2)) + 'REDACTED', text)
        text = USER_PASS.sub(r'\1REDACTED\3', text)
        text = KEY_HEADER_ARG.sub(r'\1REDACTED', text)
        text = KEY_HEADER_ARG_BARE.sub(r'\1REDACTED', text)
        text = KEY_HEADER_NAMED.sub(r'\1REDACTED', text)
        text = KEY_HEADER.sub(r'\1REDACTED', text)
        text = MYSQL_PASS.sub(r'\1REDACTED', text)
        text = SECRET_FLAG.sub(r'\1REDACTED', text)
        text = SECRET_VAR.sub(lambda m: f'{m.group(1)}=REDACTED', text)
        text = KEYLIKE.sub('REDACTED', text)
        text = EMAIL.sub('user@example.com', text)
        # The project first: it usually sits inside the home folder.
        root = self.project(cwd)
        if root:
            text = text.replace(str(cwd).rstrip('/'), root)
        for home in {self.home, self.home.replace('/var/home/', '/home/', 1)}:
            if home:
                text = text.replace(home, '/home/user')
        for name in self.names:
            text = re.sub(re.escape(name), 'user', text, flags=re.IGNORECASE)
        return text


def sessions(root):
    """Each session folder with an event log, oldest first."""
    found = [p.parent for p in Path(root).glob('*/*/events.jsonl')]
    return sorted(found, key=lambda d: (d / 'events.jsonl').stat().st_mtime)


def commands(session, redact):
    """The session's shell commands, in order: (role, command, asked)."""
    try:
        meta = json.loads((session / 'meta.json').read_text())
    except (OSError, ValueError):
        meta = {}
    cwd = meta.get('cwd', '')
    # In order, as [role, command, asked]. A call's id need not be unique
    # over a session (a provider may number each reply's calls from 0), so
    # a card is tied to the latest call with its id: it comes after it.
    calls = []
    latest = {}
    with open(session / 'events.jsonl', encoding='utf-8', errors='replace') as f:
        for line in f:
            try:
                ev = json.loads(line)
            except ValueError:
                continue
            kind = ev.get('kind')
            if kind == 'tool_call' and ev.get('name') == 'bash':
                cmd = (ev.get('args') or {}).get('command')
                if isinstance(cmd, str) and cmd.strip():
                    latest[ev.get('id')] = len(calls)
                    calls.append([ev.get('role') or 'build', cmd, False])
            elif kind == 'asked' and ev.get('id') in latest:
                calls[latest[ev['id']]][2] = True
    for role, cmd, was_asked in calls:
        yield role, redact(cmd, cwd), was_asked


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split('\n\n')[0])
    home = Path(os.environ.get('RYTER_HOME') or Path.home() / '.ryter')
    ap.add_argument('--sessions', type=Path, default=home / 'sessions')
    ap.add_argument('--out', type=Path, default=DEFAULT_OUT)
    ap.add_argument('--name', action='append', default=[],
                    help='a word to replace with "user" (a name, a client, a host); repeatable')
    args = ap.parse_args(argv)
    if not args.sessions.is_dir():
        sys.exit(f'no sessions at {args.sessions}')
    names = [os.environ.get('USER', ''), *args.name]
    redact = Redactor(Path.home(), names)
    seen = set()
    rows = []
    for session in sessions(args.sessions):
        for role, cmd, was_asked in commands(session, redact):
            if (role, cmd) in seen:
                continue
            seen.add((role, cmd))
            rows.append({'command': cmd, 'role': role, 'asked': was_asked,
                         'expect': 'ask' if was_asked else 'free'})
    args.out.parent.mkdir(parents=True, exist_ok=True)
    with open(args.out, 'w', encoding='utf-8') as f:
        for row in rows:
            f.write(json.dumps(row, ensure_ascii=False) + '\n')
    asks = sum(r['asked'] for r in rows)
    print(f'{len(rows)} commands ({asks} asked) from {len(redact.projects)} projects -> {args.out}')
    print('Read it before it goes anywhere: set "expect", delete what you would rather not keep.')


if __name__ == '__main__':
    main()
