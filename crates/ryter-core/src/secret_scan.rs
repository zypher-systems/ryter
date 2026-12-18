//! The pre-commit secret check (0.80.0): what in a commit looks like a
//! secret, by file and line, without the value.
//!
//! Two things are looked for in what a commit would add:
//! - **Lines** shaped like a key, a token or a private key block
//!   ([`kind_in_line`]): providers' key prefixes, GitHub and GitLab tokens,
//!   AWS key ids and secret keys, Slack and Stripe keys, Google keys, JSON
//!   web tokens, a password in an address, and a quoted value given to a
//!   name that says it is secret.
//! - **Files** that hold secrets by what they are ([`file_kind`]): `.env`
//!   and its kind (not an example of one), `*.pem` and `*.key` (not a
//!   public one), SSH private keys (`id_rsa`, `id_ed25519`, …), key stores
//!   (`*.p12`, `*.pfx`, `*.jks`, `*.keystore`), `.netrc`, `.pgpass` and
//!   `.git-credentials`.
//!
//! A finding names the file, the line and the kind: never the value, which
//! is what the check is there to keep out of sight.
//!
//! The shapes are those the redaction of tool output masks; this module
//! answers "where, and what kind", for a diff.

use std::sync::OnceLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

/// One thing in a commit that looks like a secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretFinding {
    /// Repository-relative path.
    pub path: String,
    /// The line in the new file (1-based); `None` when the file itself is
    /// the finding (`.env`, `id_rsa`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    /// What it looks like: "AWS access key", "private key file", …
    pub kind: String,
}

impl SecretFinding {
    /// `path:line` (or the path alone, for a file).
    pub fn place(&self) -> String {
        match self.line {
            Some(n) => format!("{}:{n}", self.path),
            None => self.path.clone(),
        }
    }
}

/// Shapes of a secret on a line, most particular first, each with its kind.
fn shapes() -> &'static [(Regex, &'static str)] {
    static SHAPES: OnceLock<Vec<(Regex, &'static str)>> = OnceLock::new();
    SHAPES.get_or_init(|| {
        [
            (
                r"-----BEGIN (?:RSA |EC |DSA |OPENSSH |PGP |ENCRYPTED )?PRIVATE KEY(?: BLOCK)?-----",
                "private key",
            ),
            (r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b", "AWS access key"),
            (
                r#"(?i)aws_?secret_?(?:access_?)?key["']?\s*[:=]\s*["']?[A-Za-z0-9/+=]{40}\b"#,
                "AWS secret key",
            ),
            (r"\bsk-ant-[A-Za-z0-9_\-]{16,}", "Anthropic key"),
            (r"\bsk-or-v1-[A-Za-z0-9_\-]{16,}", "OpenRouter key"),
            (r"\bsk-(?:proj-)?[A-Za-z0-9_\-]{20,}", "API key (sk-)"),
            (r"\bxai-[A-Za-z0-9_\-]{20,}", "xAI key"),
            (r"\btvly-[A-Za-z0-9_\-]{16,}", "Tavily key"),
            (r"\bgh[pousr]_[A-Za-z0-9]{30,}", "GitHub token"),
            (r"\bgithub_pat_[A-Za-z0-9_]{30,}", "GitHub token"),
            (r"\bglpat-[A-Za-z0-9_\-]{20,}", "GitLab token"),
            (r"\bxox[abprs]-[A-Za-z0-9\-]{10,}", "Slack token"),
            (r"\b[sr]k_live_[A-Za-z0-9]{16,}", "Stripe key"),
            (r"\bAIza[0-9A-Za-z_\-]{35}\b", "Google API key"),
            (
                r"\beyJ[A-Za-z0-9_\-]{10,}\.eyJ[A-Za-z0-9_\-]{10,}\.[A-Za-z0-9_\-]{10,}",
                "JSON web token",
            ),
        ]
        .iter()
        .map(|(p, k)| (Regex::new(p).expect("a fixed pattern"), *k))
        .collect()
    })
}

/// A password in an address: `https://user:pass@host`. The password is the
/// second group, looked at for a placeholder before it counts.
fn url_password() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| {
        Regex::new(r"(?i)\b[a-z][a-z0-9+.\-]*://([^\s/:@]+):([^\s/@]+)@[A-Za-z0-9]")
            .expect("a fixed pattern")
    })
}

/// A quoted value given to a name that says it is secret:
/// `api_key = "…"`, `"password": "…"`, `SECRET_TOKEN='…'`. The value is the
/// group, which must look like a secret, not a word or a placeholder.
fn named_value() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| {
        Regex::new(
            r#"(?i)(?:api[_-]?key|secret|token|password|passwd|private[_-]?key|access[_-]?key)[a-z0-9_\-]*["']?\s*[:=]\s*["']([^"'\s]{16,})["']"#,
        )
        .expect("a fixed pattern")
    })
}

/// Words that say a value stands in for one: `your-api-key-here`,
/// `${API_KEY}`, `<token>`, `changeme`, `xxxxxxxx`.
fn placeholder(value: &str) -> bool {
    let v = value.to_ascii_lowercase();
    [
        "${",
        "{{",
        "<",
        "%(",
        "$(",
        "process.env",
        "os.environ",
        "env(",
    ]
    .iter()
    .any(|m| v.contains(m))
        || [
            "example",
            "your",
            "changeme",
            "change_me",
            "placeholder",
            "dummy",
            "redacted",
            "xxxx",
            "****",
            "....",
            "replace",
            "fake",
            "sample",
        ]
        .iter()
        .any(|m| v.contains(m))
        || v.starts_with('$')
}

/// A value that looks random enough to be a secret: letters and digits
/// both, and not one character over and over.
fn looks_random(value: &str) -> bool {
    let letters = value.chars().any(|c| c.is_ascii_alphabetic());
    let digits = value.chars().any(|c| c.is_ascii_digit());
    let mut seen: Vec<char> = value.chars().collect();
    seen.sort_unstable();
    seen.dedup();
    letters && digits && seen.len() >= 8
}

/// What a line holds that looks like a secret, if anything.
pub fn kind_in_line(line: &str) -> Option<&'static str> {
    for (re, kind) in shapes() {
        if re.find_iter(line).any(|m| !placeholder(m.as_str())) {
            return Some(kind);
        }
    }
    if url_password()
        .captures_iter(line)
        .any(|c| !placeholder(&c[2]) && c[2].len() >= 4)
    {
        return Some("password in an address");
    }
    if named_value()
        .captures_iter(line)
        .any(|c| !placeholder(&c[1]) && looks_random(&c[1]))
    {
        return Some("secret value");
    }
    None
}

/// What a file is, when what it is makes it a secret.
pub fn file_kind(path: &str) -> Option<&'static str> {
    let name = path
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(path)
        .to_ascii_lowercase();
    let example = [".example", ".sample", ".template", ".dist", ".defaults"]
        .iter()
        .any(|e| name.ends_with(e));
    if (name == ".env" || name.starts_with(".env.") || name.ends_with(".env")) && !example {
        return Some("environment file");
    }
    let public = [".pub.pem", ".pub.key", "public.pem", "pubkey.pem"]
        .iter()
        .any(|e| name.ends_with(e));
    if (name.ends_with(".pem") || name.ends_with(".key")) && !public {
        return Some("private key file");
    }
    if [
        "id_rsa",
        "id_dsa",
        "id_ecdsa",
        "id_ed25519",
        "id_ecdsa_sk",
        "id_ed25519_sk",
    ]
    .contains(&name.as_str())
    {
        return Some("SSH private key");
    }
    if [".p12", ".pfx", ".jks", ".keystore"]
        .iter()
        .any(|e| name.ends_with(e))
    {
        return Some("key store");
    }
    if [".netrc", ".pgpass", ".git-credentials"].contains(&name.as_str()) {
        return Some("credentials file");
    }
    None
}

/// Unquote a path as git prints it with `core.quotePath` off: only a name
/// with a quote, a backslash or a control character comes in quotes.
fn unquote(p: &str) -> String {
    let Some(inner) = p.strip_prefix('"').and_then(|p| p.strip_suffix('"')) else {
        return p.to_string();
    };
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some(o) => out.push(o),
                None => {}
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// What a unified diff (`git diff -U0`, `b/` as the new side's prefix)
/// adds that looks like a secret: each added line's kind, by the new
/// file's path and line. One finding a line; removed lines are not looked
/// at (taking a secret out is what should happen).
pub fn find_in_diff(diff: &str) -> Vec<SecretFinding> {
    let mut out = Vec::new();
    let mut path: Option<String> = None;
    // Lines left in the hunk on each side, and the new side's next line.
    let (mut old_left, mut new_left, mut next) = (0u32, 0u32, 0u32);
    for line in diff.lines() {
        if old_left == 0 && new_left == 0 {
            if line.starts_with("diff --git ") {
                path = None;
            } else if let Some(p) = line.strip_prefix("+++ ") {
                path = (p != "/dev/null")
                    .then(|| unquote(p.trim_end()))
                    .map(|p| p.strip_prefix("b/").map(str::to_string).unwrap_or(p));
            } else if let Some(h) = line.strip_prefix("@@ ") {
                if let Some((o, n)) = hunk_counts(h) {
                    (old_left, new_left, next) = (o.1, n.1, n.0);
                }
            }
            continue;
        }
        if line.starts_with('\\') {
            continue;
        }
        if let Some(added) = line.strip_prefix('+') {
            if let (Some(p), Some(kind)) = (&path, kind_in_line(added)) {
                out.push(SecretFinding {
                    path: p.clone(),
                    line: Some(next),
                    kind: kind.into(),
                });
            }
            new_left = new_left.saturating_sub(1);
            next += 1;
        } else if line.starts_with('-') {
            old_left = old_left.saturating_sub(1);
        } else {
            // Context, for a diff taken with some.
            old_left = old_left.saturating_sub(1);
            new_left = new_left.saturating_sub(1);
            next += 1;
        }
    }
    out
}

/// `-a,b +c,d @@ …` → ((a, b), (c, d)); a missing count is 1.
fn hunk_counts(h: &str) -> Option<((u32, u32), (u32, u32))> {
    let mut parts = h.split_whitespace();
    let side = |s: &str| -> Option<(u32, u32)> {
        let (start, count) = s.split_once(',').unwrap_or((s, "1"));
        Some((start.parse().ok()?, count.parse().ok()?))
    };
    let old = side(parts.next()?.strip_prefix('-')?)?;
    let new = side(parts.next()?.strip_prefix('+')?)?;
    Some((old, new))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_found_by_their_shape() {
        let aws = format!("key = \"AKIA{}\"", "IOSFODNN7EXAMPLQ");
        assert_eq!(kind_in_line(&aws), Some("AWS access key"));
        let secret = format!(
            "aws_secret_access_key = {}",
            "wJalrXUtnFEMIK7MDENGbPxRfiCYzzzzzzzzzzzz"
        );
        assert_eq!(kind_in_line(&secret), Some("AWS secret key"));
        assert_eq!(
            kind_in_line("-----BEGIN OPENSSH PRIVATE KEY-----"),
            Some("private key")
        );
        assert_eq!(
            kind_in_line(&format!("k={}", "sk-ant-api03-abcdefghijklmnop0123")),
            Some("Anthropic key")
        );
        assert_eq!(
            kind_in_line(&format!(
                "t: {}",
                "ghp_abcdefghijklmnopqrstuvwxyz0123456789"
            )),
            Some("GitHub token")
        );
        assert_eq!(
            kind_in_line("url = \"https://bob:s3cr3tpw@db.internal/x\""),
            Some("password in an address")
        );
        assert_eq!(
            kind_in_line("API_TOKEN = \"a8F3kq92LmZx7Pw1Rt5v\""),
            Some("secret value")
        );
    }

    #[test]
    fn ordinary_code_and_placeholders_are_not_secrets() {
        for line in [
            "let password = read_password()?;",
            "api_key = \"your-api-key-here-please\"",
            "token = \"${GITHUB_TOKEN_FROM_ENVIRONMENT}\"",
            "url = \"https://user:${PASSWORD}@host/x\"",
            "secret = \"aaaaaaaaaaaaaaaaaaaaaaaa\"",
            "fn sk_parse(input: &str) -> bool {",
            "see https://example.org/path@v2",
            "AKIAxxxxxxxxxxxxxxxx",
        ] {
            assert_eq!(kind_in_line(line), None, "{line}");
        }
    }

    #[test]
    fn secret_files_are_found_by_their_name() {
        assert_eq!(file_kind(".env"), Some("environment file"));
        assert_eq!(file_kind("app/.env.production"), Some("environment file"));
        assert_eq!(file_kind(".env.example"), None);
        assert_eq!(file_kind("certs/server.pem"), Some("private key file"));
        assert_eq!(file_kind("release.pub.pem"), None);
        assert_eq!(file_kind("keys/id_rsa"), Some("SSH private key"));
        assert_eq!(file_kind("keys/id_rsa.pub"), None);
        assert_eq!(file_kind("store.p12"), Some("key store"));
        assert_eq!(file_kind(".git-credentials"), Some("credentials file"));
        assert_eq!(file_kind("src/credentials.rs"), None);
        assert_eq!(file_kind("src/main.rs"), None);
    }

    #[test]
    fn a_diff_names_the_file_and_the_new_line() {
        let key = format!("AKIA{}", "IOSFODNN7EXAMPLQ");
        let diff = format!(
            "diff --git a/src/conf.rs b/src/conf.rs\n\
             index 1..2 100644\n\
             --- a/src/conf.rs\n\
             +++ b/src/conf.rs\n\
             @@ -3,0 +4,2 @@ fn x()\n\
             +let region = \"eu\";\n\
             +let key = \"{key}\";\n\
             @@ -10 +12 @@\n\
             -let old = \"{key}\";\n\
             +let old = 1;\n\
             diff --git a/new b/new\n\
             new file mode 100644\n\
             --- /dev/null\n\
             +++ b/new\n\
             @@ -0,0 +1 @@\n\
             ++++ {key}\n"
        );
        let found = find_in_diff(&diff);
        assert_eq!(
            found,
            vec![
                SecretFinding {
                    path: "src/conf.rs".into(),
                    line: Some(5),
                    kind: "AWS access key".into()
                },
                SecretFinding {
                    path: "new".into(),
                    line: Some(1),
                    kind: "AWS access key".into()
                },
            ]
        );
        assert_eq!(found[0].place(), "src/conf.rs:5");
        assert!(
            !format!("{found:?}").contains(&key),
            "a finding never holds the value"
        );
    }
}
