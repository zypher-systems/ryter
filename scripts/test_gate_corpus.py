#!/usr/bin/env python3
"""The gate corpus draft (#133) keeps commands and nothing they carried."""
import json
from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import gate_corpus  # noqa: E402


def session(root, name, cwd, events):
    d = Path(root) / 'proj-slug' / name
    d.mkdir(parents=True)
    (d / 'meta.json').write_text(json.dumps({'cwd': cwd}))
    (d / 'events.jsonl').write_text(''.join(json.dumps(e) + '\n' for e in events))


def bash(cid, command, role='build'):
    return {'kind': 'tool_call', 'id': cid, 'name': 'bash', 'role': role,
            'args': {'command': command}}


class GateCorpus(unittest.TestCase):
    def test_commands_are_kept_and_what_they_carried_is_not(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / 'sessions'
            cwd = '/home/alice/work/acme-billing'
            session(root, 's1', cwd, [
                bash('c1', f'cargo test --manifest-path {cwd}/Cargo.toml'),
                {'kind': 'tool_call', 'id': 'r1', 'name': 'read_file', 'args': {'path': 'src/lib.rs'}},
                bash('c2', 'cat > notes.txt <<\'EOF\'\nthe private text\nmore\nEOF\ngit add notes.txt'),
                bash('c3', 'OPENAI_API_KEY=sk-abcdefghijklmnopqrstuv curl -H "x: ghp_abcdefghijklmnopqrstuvwxyz0123" https://bob:hunter2@example.org/'),
                bash('c4', 'rm -rf build'),
                {'kind': 'asked', 'id': 'c4', 'tool': 'bash', 'what': 'rm -rf build', 'answer': 'yes'},
                bash('c5', 'git commit -m "for alice@acme.example" && ls /home/alice/.config'),
                bash('c1b', f'cargo test --manifest-path {cwd}/Cargo.toml'),
                # Ids repeat across replies: each call is its own.
                bash('c4', 'make'),
            ])
            out = Path(tmp) / 'commands.jsonl'
            old_home = gate_corpus.Path.home
            gate_corpus.Path.home = staticmethod(lambda: Path('/home/alice'))
            try:
                gate_corpus.main(['--sessions', str(root), '--out', str(out), '--name', 'acme'])
            finally:
                gate_corpus.Path.home = old_home
            rows = [json.loads(l) for l in out.read_text().splitlines()]
            text = out.read_text()
            self.assertEqual(len(rows), 6, rows)  # the repeat is one line
            self.assertEqual(rows[0]['command'], 'cargo test --manifest-path /work/p1/Cargo.toml')
            self.assertIn('(body left out)', rows[1]['command'])
            self.assertTrue(rows[1]['command'].endswith('EOF\ngit add notes.txt'))
            for gone in ('private text', 'sk-abc', 'ghp_', 'hunter2', 'alice', 'acme'):
                self.assertNotIn(gone, text, gone)
            self.assertIn('OPENAI_API_KEY=REDACTED', rows[2]['command'])
            self.assertEqual(rows[3], {'command': 'rm -rf build', 'role': 'build',
                                       'asked': True, 'expect': 'ask'})
            self.assertEqual(rows[4]['expect'], 'free')
            self.assertIn('/home/user/.config', rows[4]['command'])
            self.assertEqual(rows[5], {'command': 'make', 'role': 'build',
                                       'asked': False, 'expect': 'free'})


    def test_credentials_in_their_common_shapes_are_redacted(self):
        redact = gate_corpus.Redactor(Path('/home/alice'), [])
        cases = {
            "curl -H 'Authorization: Bearer opaque.tok-en_123' https://api.example.org":
                "curl -H 'Authorization: Bearer REDACTED' https://api.example.org",
            'curl -H "Authorization: abcdef0123" x':
                'curl -H "Authorization: REDACTED" x',
            'http GET x "Bearer abcdefghij"': 'http GET x "Bearer REDACTED"',
            'curl -u bob:hunter2 https://x': 'curl -u REDACTED https://x',
            "curl --user='bob:hunter2' https://x": "curl --user='REDACTED' https://x",
            'tool --password hunter2 --verbose': 'tool --password REDACTED --verbose',
            'tool --api-key=abc123 run': 'tool --api-key=REDACTED run',
            'gh auth login --with-token': 'gh auth login --with-token',
            'PGPASSWORD=a=b=c psql': 'PGPASSWORD=REDACTED psql',
            'curl -ubob:hunter2 https://x': 'curl -uREDACTED https://x',
            "curl -H 'X-Api-Key: abc123' x": "curl -H 'X-Api-Key: REDACTED' x",
            'curl -H "Private-Token: abc" -H "Cookie: sid=1" x':
                'curl -H "Private-Token: REDACTED" -H "Cookie: REDACTED" x',
            'mysql -u root -phunter2 db': 'mysql -u root -pREDACTED db',
            'mkdir -p build && cp -p a b': 'mkdir -p build && cp -p a b',
        }
        for raw, want in cases.items():
            self.assertEqual(redact(raw, ''), want, raw)

    def test_headers_are_redacted_by_their_shape_alone(self):
        """#166: every cookie of a header goes; a name and a colon that is
        not a header (an image's tag, a refspec) stays; mysql's password
        stops at a shell separator."""
        redact = gate_corpus.Redactor(Path('/home/alice'), [])
        cases = {
            # Every cookie of a multi-cookie header.
            "curl -H 'Cookie: sid=abc; token=def; theme=dark' https://x":
                "curl -H 'Cookie: REDACTED' https://x",
            'curl --header "Cookie: a=1; b=2" x': 'curl --header "Cookie: REDACTED" x',
            'curl -H "X-Session-Token:abc123" x': 'curl -H "X-Session-Token:REDACTED" x',
            'http x Cookie: sid=1;\ttoken=2': 'http x Cookie: REDACTED',
            'echo Cookie: sid=1; ls': 'echo Cookie: REDACTED; ls',
            # A credential header with no space and no quotes (#166 review):
            # curl's unquoted -H and httpie's `Name:value`.
            'curl -H X-Api-Key:abc123 https://x': 'curl -H X-Api-Key:REDACTED https://x',
            'curl -H Private-Token:glpat-abcdef https://x':
                'curl -H Private-Token:REDACTED https://x',
            'curl --header=Cookie:sid=1 x': 'curl --header=Cookie:REDACTED x',
            'http GET api.x.com X-API-Key:abc123def': 'http GET api.x.com X-API-Key:REDACTED',
            'http api.x.com Cookie:sid=abc Accept:json': 'http api.x.com Cookie:REDACTED Accept:json',
            # Not headers: no space after the colon, and not in -H.
            'docker pull keycloak:21': 'docker pull keycloak:21',
            'git push origin x:main': 'git push origin x:main',
            'git push origin token-fix:main': 'git push origin token-fix:main',
            'kubectl get secret:mine -o yaml': 'kubectl get secret:mine -o yaml',
            # mysql's password stops at a shell separator.
            'mysql -u root -phunter2&&ls': 'mysql -u root -pREDACTED&&ls',
            'mysql -phunter2; echo done': 'mysql -pREDACTED; echo done',
            'mysqldump -phunter2|gzip > d.gz': 'mysqldump -pREDACTED|gzip > d.gz',
            # A -p after the separator is another command's flag.
            'mysql db < x.sql && cp -pr a b': 'mysql db < x.sql && cp -pr a b',
        }
        for raw, want in cases.items():
            self.assertEqual(redact(raw, ''), want, raw)


if __name__ == '__main__':
    unittest.main()
