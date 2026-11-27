# Gate replay corpus

`commands.jsonl` here is the user's own record of what a normal build runs
(#133): one shell command a line, each marked with what the gate should do.

```json
{"command": "cargo test", "role": "build", "asked": false, "expect": "free"}
{"command": "git push origin main", "role": "build", "asked": true, "expect": "ask"}
```

It is drafted from the user's Ryter sessions, never by a model reading them:

```sh
python3 scripts/gate_corpus.py --name <a word to hide> [--name …]
```

The script keeps the commands alone. Project folders become `/work/p1`…, the
home folder `/home/user`, the login name and each `--name` word `user`,
email addresses `user@example.com`; key-like values and secret variables are
`REDACTED`, and a here-document's body is one line. `expect` starts as what
happened (`ask` where Ryter asked). Read the file before committing it: mark
an unwanted question `free`, a command that should have asked `ask`, and
delete any line you would rather not keep.

`cargo test -p ryter-core gate_replay` then replays it through the gate and
fails naming each command the gate decides otherwise: unwanted questions
(and refusals) apart from commands that ran and should have asked. With no
`commands.jsonl` the test has nothing to replay and passes.
