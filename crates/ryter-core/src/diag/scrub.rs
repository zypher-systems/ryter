//! Take secrets out of text before it is written to a log, a crash file or
//! a bug report: the user's own keys, word for word, and anything shaped
//! like a key, a token or a password.

use std::sync::OnceLock;

use regex::Regex;

/// What a secret is replaced with.
pub const REDACTED: &str = "[redacted]";

/// The shortest of the user's own keys replaced word for word: a shorter
/// one would take ordinary words out of the text.
const MIN_SECRET: usize = 8;

/// Keys and tokens by their shape: providers' key prefixes, GitHub and
/// GitLab tokens, AWS key ids, Google keys, JSON web tokens.
fn shapes() -> &'static [Regex] {
    static SHAPES: OnceLock<Vec<Regex>> = OnceLock::new();
    SHAPES.get_or_init(|| {
        [
            // OpenAI, Anthropic (sk-ant-), OpenRouter (sk-or-v1-), DeepSeek…
            r"\bsk-[A-Za-z0-9_\-]{16,}",
            r"\bxai-[A-Za-z0-9_\-]{16,}",
            r"\btvly-[A-Za-z0-9_\-]{16,}",
            r"\bgh[pousr]_[A-Za-z0-9]{20,}",
            r"\bgithub_pat_[A-Za-z0-9_]{20,}",
            r"\bglpat-[A-Za-z0-9_\-]{16,}",
            // Stripe's secret and restricted keys.
            r"\b[sr]k_(?:live|test)_[A-Za-z0-9]{16,}",
            r"\bAKIA[0-9A-Z]{16}\b",
            r"\bAIza[0-9A-Za-z_\-]{30,}",
            r"\beyJ[A-Za-z0-9_\-]{8,}\.[A-Za-z0-9_\-]{8,}\.[A-Za-z0-9_\-]{8,}",
        ]
        .iter()
        .map(|p| Regex::new(p).expect("a fixed pattern"))
        .collect()
    })
}

/// A value after a name that says it is secret: `Authorization: Bearer …`,
/// `api_key = "…"`, `"token": "…"`, `password=…`. The name stays, so the
/// reader still sees what was there.
fn named() -> &'static [Regex] {
    static NAMED: OnceLock<Vec<Regex>> = OnceLock::new();
    NAMED.get_or_init(|| {
        [
            r"(?i)(\bbearer\s+)[A-Za-z0-9._~+/=\-]{6,}",
            r"(?i)(\bbasic\s+)[A-Za-z0-9+/=]{8,}",
            r#"(?i)((?:authorization|x-api-key|api[_-]?key|access[_-]?token|refresh[_-]?token|token|secret|password|passwd|cookie)["']?\s*[:=]\s*["']?)[^\s"',;&]{4,}"#,
            // A command-line flag that names a secret, with its value after
            // a space or `=`: `--api-key sk_…`, `--token=…`, `-auth-token …`.
            r#"(?i)((?:^|[\s"'])-{1,2}[a-z0-9_\-]*(?:key|token|secret|password|passwd|auth|cookie|credential)[a-z0-9_\-]*(?:=|\s+)["']?)[^\s"',;&]{4,}"#,
            // A password in an address: https://user:pass@host. The last
            // `@` before the host ends it, so a password holding `@` or `/`
            // (`p@ss`, `pa/ss`) goes whole, as `net::password_span` reads it.
            r#"(?i)(\b[a-z][a-z0-9+.\-]*://[^\s/:@"']+:)[^\s"'<>]+(@)[a-z0-9\[]"#,
            // The same with no scheme, as a proxy may be written:
            // `user:pass@proxy:3128`. A port after the host, so ordinary
            // text with a colon and an `@` stays.
            r#"(?i)((?:^|[\s"'=(,])[^\s"'/:@=(),]+:)[^\s"'/<>][^\s"'<>]*(@)[a-z0-9.\-]+:[0-9]{1,5}\b"#,
        ]
        .iter()
        .map(|p| Regex::new(p).expect("a fixed pattern"))
        .collect()
    })
}

/// A command-line word that names a secret and takes the next word as its
/// value: `--api-key`, `--token`, `-password`. Not `--token=…`, whose value
/// is in the same word.
pub fn secret_flag(word: &str) -> bool {
    let name = word.trim_start_matches('-');
    if name.len() == word.len() || name.is_empty() || name.contains('=') {
        return false;
    }
    let n = name.to_ascii_lowercase();
    [
        "key",
        "token",
        "secret",
        "password",
        "passwd",
        "auth",
        "cookie",
        "credential",
    ]
    .iter()
    .any(|w| n.contains(w))
}

/// The values a command line gives to secret-naming flags: the word after
/// `--api-key`, and the part after `=` in `--token=…`. For a server's
/// `args`, or its `command` split on spaces.
pub fn secret_args<'a, I>(words: I) -> Vec<String>
where
    I: IntoIterator<Item = &'a str>,
{
    let mut out = Vec::new();
    let mut take_next = false;
    for w in words {
        if take_next {
            out.push(w.to_string());
            take_next = false;
            continue;
        }
        if let Some((flag, value)) = w.split_once('=') {
            if secret_flag(flag) && !value.is_empty() {
                out.push(value.to_string());
            }
            continue;
        }
        take_next = secret_flag(w);
    }
    out
}

/// Takes secrets out of text: the user's own keys, word for word, then
/// whatever is shaped like one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Scrubber {
    /// The user's keys and tokens, longest first.
    secrets: Vec<String>,
}

impl Scrubber {
    /// A scrubber that knows `secrets` (the user's keys) as well as the
    /// shapes. Blank and short ones are left out.
    pub fn new<I, S>(secrets: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let mut s = Self::default();
        s.add(secrets);
        s
    }

    /// Know these keys too.
    pub fn add<I, S>(&mut self, secrets: I)
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        for k in secrets {
            let k: String = k.into();
            let k = k.trim().to_string();
            if k.chars().count() >= MIN_SECRET && !self.secrets.contains(&k) {
                self.secrets.push(k);
            }
        }
        // Longest first: a key that holds another is taken whole.
        self.secrets.sort_by_key(|k| std::cmp::Reverse(k.len()));
    }

    /// How many of the user's own keys it knows.
    pub fn known(&self) -> usize {
        self.secrets.len()
    }

    /// `text` with every secret replaced by [`REDACTED`].
    pub fn scrub(&self, text: &str) -> String {
        let mut out = text.to_string();
        for k in &self.secrets {
            if out.contains(k.as_str()) {
                out = out.replace(k.as_str(), REDACTED);
            }
        }
        for re in shapes() {
            out = re.replace_all(&out, REDACTED).into_owned();
        }
        for re in named() {
            out = re
                .replace_all(&out, |c: &regex::Captures<'_>| {
                    let value = &c[0][c[1].len()..];
                    // `Authorization: Bearer [redacted]` is done already:
                    // the scheme's word is no secret.
                    let scheme = value.eq_ignore_ascii_case("bearer")
                        || value.eq_ignore_ascii_case("basic")
                        || value.starts_with("[redacted");
                    if scheme {
                        return c[0].to_string();
                    }
                    // What follows the value (an address's `@host`) stays.
                    let whole = c.get(0).expect("a match");
                    let tail = c
                        .get(2)
                        .map_or("", |m| &whole.as_str()[m.start() - whole.start()..]);
                    format!("{}{REDACTED}{tail}", &c[1])
                })
                .into_owned();
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_users_keys_go_word_for_word() {
        let s = Scrubber::new(["my-own-key-1234567", "short", "  "]);
        assert_eq!(s.known(), 1, "a short or blank key is not one");
        assert_eq!(
            s.scrub("sent my-own-key-1234567 to the host"),
            "sent [redacted] to the host"
        );
        assert_eq!(s.scrub("short words stay"), "short words stay");
    }

    #[test]
    fn shaped_keys_and_named_values_go() {
        let s = Scrubber::default();
        let cases = [
            (
                "key sk-ant-api03-abcdefghijklmnopqrstuv end",
                "key [redacted] end",
            ),
            ("sk-or-v1-0123456789abcdef0123", "[redacted]"),
            ("xai-ABCDEFGHIJKLMNOPQRSTUV", "[redacted]"),
            ("tok ghp_abcdefghijklmnopqrstuvwxyz0123", "tok [redacted]"),
            ("AKIAABCDEFGHIJKLMNOP", "[redacted]"),
            (
                "Authorization: Bearer abc.def-ghi_123",
                "Authorization: Bearer [redacted]",
            ),
            ("api_key = \"plainvalue99\"", "api_key = \"[redacted]\""),
            ("{\"token\": \"t0p-s3cret\"}", "{\"token\": \"[redacted]\"}"),
            ("password=hunter22&x=1", "password=[redacted]&x=1"),
            (
                "stripe sk_live_51Habcdefghijklmnopqrst",
                "stripe [redacted]",
            ),
            (
                "server --token abcdef123456 --port 9",
                "server --token [redacted] --port 9",
            ),
            (
                "npx srv --api-key=plainvalue99",
                "npx srv --api-key=[redacted]",
            ),
            (
                "https://me:pa55word@proxy.local:8080/",
                "https://me:[redacted]@proxy.local:8080/",
            ),
            // A password holding `@` or `/`, taken to the last `@`.
            (
                "proxy http://user:p@ss@proxy:3128 refused",
                "proxy http://user:[redacted]@proxy:3128 refused",
            ),
            (
                "proxy = \"http://user:pa/ss@proxy:3128\"",
                "proxy = \"http://user:[redacted]@proxy:3128\"",
            ),
            // No scheme.
            (
                "via user:password@proxy:3128 (settings)",
                "via user:[redacted]@proxy:3128 (settings)",
            ),
            (
                "proxy = \"alice:p@/ss@proxy.corp:8080\"",
                "proxy = \"alice:[redacted]@proxy.corp:8080\"",
            ),
        ];
        for (text, want) in cases {
            assert_eq!(s.scrub(text), want, "{text}");
        }
        // Ordinary text is left alone.
        let plain = "run with --verbose --max-turns 4 and -k";
        assert_eq!(s.scrub(plain), plain);
        let plain = "turn 3 finished · 4 tools · 1200 ms · status 429 from openrouter";
        assert_eq!(s.scrub(plain), plain);
        for plain in [
            "mail me@example.org at 10:30",
            "git@codevault.sh:org/repo.git",
            "http://proxy:3128 and https://example.org/a@b",
        ] {
            assert_eq!(s.scrub(plain), plain);
        }
    }

    #[test]
    fn flags_that_name_a_secret_give_up_their_values() {
        assert!(secret_flag("--api-key"));
        assert!(secret_flag("-token"));
        assert!(secret_flag("--Auth-Token"));
        assert!(!secret_flag("--verbose"));
        assert!(!secret_flag("token"), "a bare word is no flag");
        assert!(!secret_flag("--token=x"));
        let args = [
            "-y",
            "@stripe/mcp",
            "--api-key",
            "sk_live_51Habc",
            "--secret=s3cr3t-value",
            "--port",
            "8080",
        ];
        assert_eq!(
            secret_args(args),
            vec!["sk_live_51Habc".to_string(), "s3cr3t-value".to_string()]
        );
        assert_eq!(
            secret_args("server --token abcdef123456".split_whitespace()),
            vec!["abcdef123456".to_string()]
        );
    }
}
