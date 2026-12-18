---
name: init
description: Draft this project's instructions file (RYTER.md, or AGENTS.md where the project uses that) from what the project holds, show it to the user, and write it only when they say yes.
user-invocable: true
model-invocable: false
---

# Init: draft this project's instructions

The user asked you to draft the file Ryter puts in front of the model on every message in this project. Read the project, draft the file, show the user the whole draft, and write it only once they have said yes.

## Which file

- `AGENTS.md` if the project's top folder already has an `AGENTS.md` and no `RYTER.md`: that is the file this project uses, and other tools read it too.
- `RYTER.md` otherwise.
- If the file already exists, read it first. Draft changes to it, not a new file, and keep what the user wrote unless it is wrong.

## Read the project first

Look before you write. Use the project map in your instructions, then `list_dir`, `glob`, `grep` and `read_file`:

- The README and any docs for contributors (`CONTRIBUTING.md`, `docs/`).
- The manifests: `Cargo.toml`, `package.json`, `pyproject.toml`, `go.mod`, a `Makefile`, `justfile` or the like. They name the commands.
- The CI workflows (`.github/workflows`, `.codevault/workflows`, `.gitlab-ci.yml`): what has to pass, and how it is run.
- Ryter's run file (`.ryter/run.toml`), if there is one.
- A few source files, to see the conventions the code follows.

Don't run the project's commands to find out what they do: read them.

## What goes in it

Short, specific, and only what a newcomer could not see at a glance. It is read on every message, so every line costs.

- **What this is:** one or two sentences.
- **Commands:** how to build, test, lint and format, exactly as they are run here. A single test, if the tool can.
- **Layout:** the folders that matter and what is in each, in a few lines.
- **Conventions:** what the code does that a newcomer would get wrong: error handling, naming, where tests go, what not to edit (generated files, vendored code).
- **Before saying a change is done:** what has to pass.

Leave out what any developer knows, what the README already explains at length, and anything you are guessing. Don't invent a command or a rule: if you could not find it, leave it out, and say so to the user. Aim for under 60 lines.

## Ask before writing

Never write the file without the user's yes in this conversation.

1. Call `ask_user` with the whole draft in the question, in a fenced block, headed by where it would go (`./RYTER.md` or `./AGENTS.md`). Give the options in this order: `Change something`, `Don't write it`, `Write it`. Writing is never the first option, so an answer made without reading picks nothing that writes.
2. `Change something`: ask what to change, make the change, and ask again with the whole new draft.
3. `Don't write it`: write nothing. Say in one line that nothing was written.
4. `Write it`: if you are in plan mode, call `request_hat` for build with the reason `write the drafted <file>`. Then write the file with `write` (a new file) or `search_replace` (changes to one that exists). Ryter's own permission card shows the change as it would for any edit.

## After

Say in one line which file you wrote and that Ryter reads it from the next message on. Name anything you left out because you could not find it.
