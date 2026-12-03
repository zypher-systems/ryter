#!/usr/bin/env python3
"""Decides whether CI's long jobs must run for this commit.

Patch branches reach dev, and dev reaches main, by fast-forward, so the commit a
release PR tests is usually one CI already passed on its patch branch. This asks
codevault for earlier successful runs of this workflow and skips the long jobs when:

  * this exact commit already passed them, or
  * every change since a commit that passed is a file the workflow ignores
    (IGNORED below, kept in step with paths-ignore in ci.yml), with no merges.

A change that touches .codevault/ or tools/ci/ always runs everything, and so does
any error: the safe answer is to test.

It runs from a trusted copy (the PR's base, or dev), never the change's own.
Writes skip=true|false and reason=... to $GITHUB_OUTPUT.
"""
import json
import os
import subprocess
import sys
import urllib.parse
import urllib.request

# Ryter's documentation. Not every `.md`: prompts, skills and test fixtures are
# Markdown files that are compiled in or read by tests.
IGNORED_PREFIXES = ("docs/",)
IGNORED_FILES = (
    "README.md",
    "ROADMAP.md",
    "DECISIONS.md",
    "LICENSE",
    ".github/README.md",
    "bench/README.md",
)
# A change to how Ryter's CI runs always runs everything.
ALWAYS_FULL = (".codevault/", "tools/ci/")
PAGES, PAGE_SIZE = 5, 50


def emit(skip: bool, reason: str) -> None:
    print(("Skipping long jobs: " if skip else "Running everything: ") + reason)
    out = os.environ.get("GITHUB_OUTPUT")
    if out:
        with open(out, "a") as f:
            f.write(f"skip={'true' if skip else 'false'}\nreason={reason}\n")


def git(*args: str) -> subprocess.CompletedProcess:
    return subprocess.run(["git", *args], capture_output=True, text=True)


def ignored(path: str) -> bool:
    return path in IGNORED_FILES or path.startswith(IGNORED_PREFIXES)


def passed_shas(api: str, repo: str, workflow: str, token: str) -> dict:
    """sha -> run number for recent push/PR runs that passed every long job."""
    # Every long job a run must have passed, comma-separated (CI_LONG_JOBS).
    long_jobs = [j for j in os.environ.get("CI_LONG_JOBS", "test").split(",") if j]
    url = f"{api}/repos/{repo.replace('/', '~', 1)}/pipelines"
    found, before = {}, None
    for _ in range(PAGES):
        q = {"limit": str(PAGE_SIZE), "status": "success", "workflow": workflow}
        if before is not None:
            q["before"] = str(before)
        req = urllib.request.Request(f"{url}?{urllib.parse.urlencode(q)}")
        if token:
            req.add_header("Authorization", f"Bearer {token}")
        with urllib.request.urlopen(req, timeout=20) as resp:
            runs = json.load(resp).get("runs", [])
        for run in runs:
            if run.get("event") not in ("push", "pull_request"):
                continue
            jobs = {j.get("key"): j.get("status") for j in run.get("jobs", [])}
            if all(jobs.get(j) == "success" for j in long_jobs):
                found.setdefault(run.get("sha"), run.get("number"))
        if len(runs) < PAGE_SIZE:
            break
        before = runs[-1].get("number")
    return found


def changed(a: str, b: str):
    r = git("diff", "--name-only", f"{a}..{b}")
    return None if r.returncode else [p for p in r.stdout.splitlines() if p]


def main() -> None:
    env = os.environ
    sha, base = env["CI_SHA"], env.get("CI_BASE", "")
    if base and base.strip("0"):
        files = changed(base, sha)
        if files is None:
            return emit(False, f"couldn't diff {base[:12]}..{sha[:12]}")
        if any(p.startswith(ALWAYS_FULL) for p in files):
            return emit(False, "this change edits CI")
    try:
        passed = passed_shas(env["CI_API"], env["CI_REPO"], env["CI_WORKFLOW"], env.get("CI_TOKEN", ""))
    except Exception as e:  # noqa: BLE001 - any failure means test everything
        return emit(False, f"couldn't read earlier runs from codevault ({e})")
    if sha in passed:
        return emit(True, f"{sha[:12]} already passed in run #{passed[sha]}")
    for anc, num in passed.items():
        if not anc or git("merge-base", "--is-ancestor", anc, sha).returncode:
            continue
        if git("rev-list", "--merges", f"{anc}..{sha}").stdout.strip():
            continue
        files = changed(anc, sha)
        if files is not None and all(ignored(p) for p in files):
            return emit(True, f"only ignored files changed since {anc[:12]}, which passed in run #{num}")
    emit(False, f"no earlier passing run covers {sha[:12]}")


if __name__ == "__main__":
    try:
        main()
    except Exception as e:  # noqa: BLE001
        emit(False, f"decision script failed ({e})")
        sys.exit(0)
