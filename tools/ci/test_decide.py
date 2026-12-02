"""Tests for decide.py: python3 -m unittest discover -s tools/ci -p 'test_*.py'."""
import http.server
import json
import os
import subprocess
import sys
import tempfile
import threading
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import decide  # noqa: E402


class Ignored(unittest.TestCase):
    def test_documentation_is_ignored(self):
        for p in ("docs/guide.md", "docs/screenshots/plan.png", "README.md", "ROADMAP.md",
                  "DECISIONS.md", "LICENSE", ".github/README.md", "bench/README.md"):
            self.assertTrue(decide.ignored(p), p)

    def test_markdown_that_is_built_or_tested_is_not(self):
        for p in ("prompts/solo.md", "crates/ryter-core/skills/rules/SKILL.md",
                  "crates/ryter-core/fixtures/persisted/0.56.4/project/.ryter/plan.md",
                  "bench/runner-script/repo/README.md", "RYTER.md", "Cargo.toml",
                  "crates/ryter-app/src/lib.rs", ".github/readme.py"):
            self.assertFalse(decide.ignored(p), p)


class Decide(unittest.TestCase):
    """main() against a scratch repository and a stand-in for codevault's API."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.repo = Path(self.tmp.name)
        self.git("init", "-q")
        self.runs = []
        runs = self.runs

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *_):
                pass

            def do_GET(self):
                body = json.dumps({"runs": runs}).encode()
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        self.addCleanup(self.server.server_close)
        self.addCleanup(self.server.shutdown)

    def git(self, *args):
        env = {**os.environ, "GIT_CONFIG_GLOBAL": os.devnull, "GIT_CONFIG_NOSYSTEM": "1"}
        out = subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@t", *args],
                             cwd=self.repo, env=env, capture_output=True, text=True, check=True)
        return out.stdout.strip()

    def commit(self, path, text):
        f = self.repo / path
        f.parent.mkdir(parents=True, exist_ok=True)
        f.write_text(text)
        self.git("add", "-A")
        self.git("commit", "-qm", path)
        return self.git("rev-parse", "HEAD")

    def passed(self, sha, number=7, jobs=("clippy", "test", "deps")):
        self.runs.append({"event": "push", "sha": sha, "number": number,
                          "jobs": [{"key": j, "status": "success"} for j in jobs]})

    def decide(self, sha, base=""):
        out = self.repo / "out"
        out.write_text("")
        env = {"CI_SHA": sha, "CI_BASE": base, "CI_REPO": "o/r", "CI_WORKFLOW": "ci",
               "CI_API": f"http://127.0.0.1:{self.server.server_port}",
               "CI_LONG_JOBS": "clippy,test,deps", "GITHUB_OUTPUT": str(out)}
        old_env, old_cwd = dict(os.environ), os.getcwd()
        os.environ.update(env)
        os.chdir(self.repo)
        try:
            decide.main()
        finally:
            os.chdir(old_cwd)
            os.environ.clear()
            os.environ.update(old_env)
        return dict(line.split("=", 1) for line in out.read_text().splitlines())

    def test_a_commit_that_passed_is_skipped(self):
        sha = self.commit("src/a.rs", "1")
        self.passed(sha)
        self.assertEqual(self.decide(sha)["skip"], "true")

    def test_documentation_after_a_passed_commit_is_skipped(self):
        tested = self.commit("src/a.rs", "1")
        self.passed(tested)
        head = self.commit("docs/releases/v1.md", "notes")
        head = self.commit("README.md", "readme")
        self.assertEqual(self.decide(head)["skip"], "true")

    def test_code_after_a_passed_commit_runs(self):
        tested = self.commit("src/a.rs", "1")
        self.passed(tested)
        head = self.commit("prompts/solo.md", "a prompt is code")
        self.assertEqual(self.decide(head)["skip"], "false")

    def test_a_run_missing_a_long_job_does_not_count(self):
        sha = self.commit("src/a.rs", "1")
        self.passed(sha, jobs=("clippy", "test"))
        self.assertEqual(self.decide(sha)["skip"], "false")

    def test_a_change_to_ci_runs_everything(self):
        base = self.commit("src/a.rs", "1")
        head = self.commit(".codevault/workflows/ci.yml", "x")
        self.passed(head)
        self.assertEqual(self.decide(head, base=base)["skip"], "false")

    def test_an_unreachable_api_runs_everything(self):
        sha = self.commit("src/a.rs", "1")
        self.server.shutdown()
        self.server.server_close()
        self.assertEqual(self.decide(sha)["skip"], "false")


if __name__ == "__main__":
    unittest.main()
