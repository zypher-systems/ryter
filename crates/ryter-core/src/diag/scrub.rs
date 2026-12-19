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
        ]
        .iter()
        .map(|p| Regex::new(p).expect("a fixed pattern"))
        .collect()
    })
}

/// Words that say a name's value is secret wherever they stand in it:
/// `DB_PASSWORD`, `client_secret`, `OPENAI_APIKEY`, `accessToken`.
const SECRET_INSIDE: &[&str] = &[
    "password",
    "passwd",
    "passphrase",
    "secret",
    "credential",
    "apikey",
    "accesstoken",
    "authtoken",
    "apitoken",
    "refreshtoken",
];

/// Words that say a name's value is secret only as a whole part of it:
/// `X-Api-Key` and `GH_TOKEN`, but not `HOTKEY`, `KEYCLOAK_REALM`,
/// `GIT_AUTHOR_NAME` or `OAUTH_PROVIDER`.
const SECRET_PARTS: &[&str] = &[
    "key",
    "token",
    "auth",
    "authorization",
    "cookie",
    "pass",
    "pwd",
    "pat",
    "bearer",
];

/// A last part that says the name holds something about a secret, not the
/// secret: `AUTH_MODE`, `token_type`, `PASSWORD_FILE`, `KEY_ID`.
const NOT_SECRET_LAST: &[&str] = &[
    "type", "mode", "name", "provider", "method", "kind", "scheme", "url", "uri", "file", "path",
    "dir", "host", "port", "id", "user", "username", "realm", "endpoint", "header", "env", "var",
    "expiry", "expires", "ttl", "length", "len", "size", "format", "version",
];

/// A name's parts, lower case: split where it is not a letter or digit and
/// where a lower-case letter meets an upper-case one (`apiKey`).
fn name_parts(name: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut prev_lower = false;
    for c in name.chars() {
        if !c.is_ascii_alphanumeric() {
            if !cur.is_empty() {
                parts.push(std::mem::take(&mut cur));
            }
            prev_lower = false;
            continue;
        }
        if c.is_ascii_uppercase() && prev_lower && !cur.is_empty() {
            parts.push(std::mem::take(&mut cur));
        }
        prev_lower = c.is_ascii_lowercase() || c.is_ascii_digit();
        cur.push(c.to_ascii_lowercase());
    }
    if !cur.is_empty() {
        parts.push(cur);
    }
    parts
}

/// Whether a field's name says its value is a secret: `api_key`,
/// `GITHUB_TOKEN`, `OPENAI_API_KEY`, `DB_PASSWORD`, `Authorization`,
/// `X-Api-Key`, `apiKey`. Its words are read as whole parts, so
/// `GIT_AUTHOR_NAME`, `HOTKEY` and `KEYCLOAK_REALM` are not, and a name
/// that ends in what it says about one (`AUTH_MODE`, `token_type`,
/// `PASSWORD_FILE`) is not either.
pub fn secret_name(name: &str) -> bool {
    let parts = name_parts(name);
    if parts
        .last()
        .is_none_or(|l| NOT_SECRET_LAST.contains(&l.as_str()))
    {
        return false;
    }
    let joined = parts.concat();
    SECRET_INSIDE.iter().any(|w| joined.contains(w))
        || parts.iter().any(|p| SECRET_PARTS.contains(&p.as_str()))
}

/// A command-line word that names a secret and takes the next word as its
/// value: `--api-key`, `--token`, `-password`. Not `--token=…`, whose value
/// is in the same word.
pub fn secret_flag(word: &str) -> bool {
    let name = word.trim_start_matches('-');
    if name.len() == word.len() || name.is_empty() || name.contains('=') {
        return false;
    }
    secret_name(name)
}

/// The shortest value from a field named as a secret ([`secret_name`])
/// that is taken out where it stands as a word of its own
/// ([`Scrubber::add_named`]). Shorter ones would take ordinary words out.
pub const MIN_NAMED: usize = 4;

/// Values that stand in for a key rather than being one, so they are never
/// taken out of the log: a local server's `ollama`, `none`, `dummy`, a
/// filled-in example (`sk-xxx`, `your-api-key`, `****`, `<key>`) or a
/// variable's name (`${OPENAI_API_KEY}`). A small list, kept to what is
/// written where no key is needed.
pub fn placeholder(value: &str) -> bool {
    const WORDS: &[&str] = &[
        "ollama",
        "lmstudio",
        "lm-studio",
        "none",
        "null",
        "nil",
        "empty",
        "unset",
        "unused",
        "dummy",
        "test",
        "example",
        "changeme",
        "change-me",
        "placeholder",
        "not-needed",
        "notneeded",
        "no-key",
        "nokey",
        "anything",
        "key",
        "apikey",
        "api-key",
        "api_key",
        "token",
        "secret",
        "password",
        "your-key",
        "your-api-key",
        "your_api_key",
        "true",
        "false",
    ];
    let v = value.trim();
    let low = v.to_ascii_lowercase();
    if v.is_empty() || WORDS.contains(&low.as_str()) {
        return true;
    }
    // `<key>`, `{{key}}`, `${OPENAI_API_KEY}`, `$OPENAI_API_KEY`.
    if (v.starts_with('<') && v.ends_with('>'))
        || (v.starts_with("{{") && v.ends_with("}}"))
        || (v.starts_with("${") && v.ends_with('}'))
        || env_var_ref(v)
    {
        return true;
    }
    // `sk-xxx`, `xxxxxxxx`, `****`, `sk-or-...`: one filler character over
    // and over, after at most a short prefix of letters (`sk-`, `sk-or-`).
    // A long value that only ends so (`a8Fz…-000`) is a key.
    let tail = v.rsplit(['-', '_']).next().unwrap_or(v);
    let prefix = &v[..v.len() - tail.len()];
    if prefix.chars().count() > 8
        || !prefix
            .chars()
            .all(|c| c.is_ascii_alphabetic() || c == '-' || c == '_')
    {
        return false;
    }
    let mut chars = tail.chars();
    match chars.next() {
        Some(c) if matches!(c.to_ascii_lowercase(), 'x' | '*' | '.' | '#' | '?' | '0') => {
            tail.chars().count() >= 3 && chars.all(|d| d.eq_ignore_ascii_case(&c))
        }
        _ => false,
    }
}

/// `$OPENAI_API_KEY`: a `$` and an environment variable's name, upper
/// case. `$uperSecret99` is a password that starts with `$`.
fn env_var_ref(v: &str) -> bool {
    let Some(name) = v.strip_prefix('$') else {
        return false;
    };
    name.starts_with(|c: char| c.is_ascii_uppercase() || c == '_')
        && name
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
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
    /// Passwords taken out however short ([`Self::add_exact`]): a proxy's,
    /// longest first.
    exact: Vec<String>,
    /// Short values of fields named as secrets ([`Self::add_named`]),
    /// taken out where they stand as a word of their own, longest first.
    words: Vec<String>,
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

    /// Know these passwords too, whatever their length: a proxy's, which
    /// may be a single character. Only an empty one, or the screens'
    /// `***` stand-in, is left out. One shorter than a key's least is
    /// taken out where it stands as a word of its own ([`replace_exact`]),
    /// so a password `x` doesn't take the `x` out of `proxy`.
    pub fn add_exact<I, S>(&mut self, passwords: I)
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        for p in passwords {
            let p: String = p.into();
            if !p.is_empty() && p != "***" && !self.exact.contains(&p) {
                self.exact.push(p);
            }
        }
        self.exact.sort_by_key(|k| std::cmp::Reverse(k.len()));
    }

    /// Know these values of fields named as secrets ([`secret_name`]): a
    /// connection's key, an MCP server's `*_TOKEN` or `*_KEY`, the word
    /// after `--api-key`, the search key. One of a key's length or more
    /// ([`Self::add`]) goes wherever it is; a shorter one, of at least
    /// [`MIN_NAMED`] characters, where it stands as a word of its own
    /// ([`replace_word`]), so a key `ab12` leaves `ab123` alone. A
    /// [`placeholder`] (`ollama`, `none`, `sk-xxx`) is no secret and stays.
    pub fn add_named<I, S>(&mut self, values: I)
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let mut long = Vec::new();
        for v in values {
            let v: String = v.into();
            let v = v.trim().to_string();
            if placeholder(&v) {
                continue;
            }
            let n = v.chars().count();
            if n >= MIN_SECRET {
                long.push(v);
            } else if n >= MIN_NAMED && !self.words.contains(&v) {
                self.words.push(v);
            }
        }
        self.add(long);
        self.words.sort_by_key(|k| std::cmp::Reverse(k.len()));
    }

    /// Know what `other` knows too.
    pub fn merge(&mut self, other: &Scrubber) {
        self.add(other.secrets.iter().cloned());
        self.add_exact(other.exact.iter().cloned());
        self.add_named(other.words.iter().cloned());
    }

    /// How many of the user's own keys and passwords it knows.
    pub fn known(&self) -> usize {
        self.secrets.len() + self.exact.len() + self.words.len()
    }

    /// `text` with every secret replaced by [`REDACTED`].
    pub fn scrub(&self, text: &str) -> String {
        self.scrub_with(text, false)
    }

    /// [`Self::scrub`] for a whole quoted value (a TOML string), read as if
    /// in quotes: an address's password in it may hold a space, or start
    /// or end with one.
    pub fn scrub_value(&self, text: &str) -> String {
        self.scrub_with(text, true)
    }

    fn scrub_with(&self, text: &str, quoted: bool) -> String {
        let mut out = text.to_string();
        for k in &self.secrets {
            if out.contains(k.as_str()) {
                out = out.replace(k.as_str(), REDACTED);
            }
        }
        for p in &self.exact {
            out = replace_exact(&out, p, REDACTED);
        }
        for w in &self.words {
            out = replace_word(&out, w, REDACTED);
        }
        out = hide_userinfo_with(&out, quoted);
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
                    format!("{}{REDACTED}", &c[1])
                })
                .into_owned();
        }
        out
    }
}

/// `text` with `secret` put as `with`. A secret shorter than a key's least
/// ([`MIN_SECRET`]) goes only where it stands as an address's password:
/// after a `:` and before an `@` (`alice:x@proxy`, `alice:pa%20ss@proxy`),
/// and not as part of a longer word (where its first or last character is
/// a letter or a digit, the character beside it there is not). So a
/// password `test` leaves "the test failed" alone, and `//` every URL's
/// `//`; elsewhere [`hide_userinfo`] finds what is shaped as an address.
pub fn replace_exact(text: &str, secret: &str, with: &str) -> String {
    if secret.is_empty() || !text.contains(secret) {
        return text.to_string();
    }
    if secret.chars().count() >= MIN_SECRET {
        return text.replace(secret, with);
    }
    let word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    let open = word(secret.chars().next());
    let close = word(secret.chars().next_back());
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for (i, _) in text.match_indices(secret) {
        let end = i + secret.len();
        let before = text[..i].chars().next_back();
        let after = text[end..].chars().next();
        if (open && word(before)) || (close && word(after)) {
            continue;
        }
        if before != Some(':') || after != Some('@') {
            continue;
        }
        out.push_str(&text[last..i]);
        out.push_str(with);
        last = end;
    }
    out.push_str(&text[last..]);
    out
}

/// `text` with `secret` put as `with` wherever it stands as a word of its
/// own: where its first or last character is a letter, a digit or `_`, the
/// character beside it there is none of those. So a key `ab12` goes from
/// `key ab12 sent` and `token=ab12`, not from `ab123` or `xab12`.
pub fn replace_word(text: &str, secret: &str, with: &str) -> String {
    if secret.is_empty() || !text.contains(secret) {
        return text.to_string();
    }
    let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
    let open = word(secret.chars().next());
    let close = word(secret.chars().next_back());
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for (i, _) in text.match_indices(secret) {
        if i < last {
            continue;
        }
        let end = i + secret.len();
        if (open && word(text[..i].chars().next_back()))
            || (close && word(text[end..].chars().next()))
        {
            continue;
        }
        out.push_str(&text[last..i]);
        out.push_str(with);
        last = end;
    }
    out.push_str(&text[last..]);
    out
}

/// Where a host starts at `i` (after an `@`): a name or an IPv4 address
/// (letters, digits, `-`, `.`, `_`), or an IPv6 address in brackets, then
/// a port if one follows. `None` when there is no host there, or when
/// another `@` follows it: the user part ends at the last `@`, as
/// `net::password_span` reads it, so this `@` is inside a password.
fn host_after(text: &str, i: usize) -> Option<usize> {
    let rest = &text[i..];
    let mut j = if let Some(inner) = rest.strip_prefix('[') {
        let close = inner.find(']')?;
        let addr = &inner[..close];
        if addr.is_empty()
            || !addr.contains(':')
            || addr
                .chars()
                .any(|c| c.is_whitespace() || c == '@' || c == '[')
        {
            return None;
        }
        close + 2
    } else {
        let first = rest.chars().next()?;
        if !first.is_alphanumeric() {
            return None;
        }
        rest.find(|c: char| !(c.is_alphanumeric() || matches!(c, '-' | '.' | '_')))
            .unwrap_or(rest.len())
    };
    if let Some(port) = rest[j..].strip_prefix(':') {
        let digits = port.bytes().take_while(u8::is_ascii_digit).count();
        if (1..=5).contains(&digits) {
            j += 1 + digits;
        }
    }
    (!rest[j..].starts_with('@')).then_some(i + j)
}

/// A URI scheme's word, which before `:` starts a link (`mailto:bob@host`,
/// `ssh:git@host`), not a user's name.
fn scheme_word(user: &str) -> bool {
    [
        "mailto", "ssh", "git", "http", "https", "ftp", "file", "news",
    ]
    .iter()
    .any(|w| user.eq_ignore_ascii_case(w))
}

/// The password of a user part that ends at the `@` at `at` and starts at
/// `from`: what lies between the user's `:` and the `@`, as
/// `net::password_span` reads an address. With a scheme (`socks5://`,
/// `http://`…) in it, the user part starts after the scheme; without, at
/// `from`, after any `=`, quote or bracket that opens the value. `spaces`
/// lets the password hold spaces (a quoted value); the user never does.
fn password_from(
    text: &str,
    from: usize,
    at: usize,
    spaces: bool,
) -> Option<std::ops::Range<usize>> {
    let seg = &text[from..at];
    let (start, user_ok): (usize, fn(&str) -> bool) = match seg.find("://") {
        Some(s) => (from + s + 3, |u: &str| !u.contains('/')),
        None => {
            let colon = seg.find(':')?;
            let open = seg[..colon]
                .rfind(['"', '\'', '=', '(', '<', '[', '{', ',', ';'])
                .map_or(0, |k| k + 1);
            // `mailto:bob@host` is a link, not a user and a password.
            (from + open, |u: &str| {
                !u.is_empty() && !u.contains('/') && !scheme_word(u)
            })
        }
    };
    let user_part = &text[start..at];
    let colon = user_part.find(':')?;
    let user = &user_part[..colon];
    let pw = &user_part[colon + 1..];
    // In quotes a password may start or end with a space as well as hold
    // one; unquoted, a space ends the word it is in.
    if !user_ok(user)
        || user.chars().any(char::is_whitespace)
        || pw.is_empty()
        || (!spaces && pw.chars().any(char::is_whitespace))
    {
        return None;
    }
    Some(start + colon + 1..at)
}

/// The password of a whole quoted value's address, from `line` to the `@`
/// at `at`, when the text before the `@` has spaces: the user is the
/// space-free word that ends at a `:`, the first such; the password runs
/// from there to the `@`. A `:` with a space after it is a label's
/// (`team: alice and bob@list`) unless one word alone follows it there
/// (`alice: pass@proxy`, a password that starts with a space). `None`
/// where no `:` qualifies.
fn quoted_password(text: &str, line: usize, at: usize) -> Option<std::ops::Range<usize>> {
    let seg = &text[line..at];
    for (c, _) in seg.match_indices(':') {
        let pw = &seg[c + 1..];
        if pw.starts_with(char::is_whitespace) && pw.trim().contains(char::is_whitespace) {
            continue;
        }
        let word = seg[..c]
            .rfind(char::is_whitespace)
            .map_or(0, |w| w + seg[w..].chars().next().map_or(1, char::len_utf8));
        if word == c {
            continue;
        }
        if let Some(r) = password_from(text, line + word, at, true) {
            return Some(r);
        }
    }
    None
}

/// Every password in an address in `text`, taken out: `user:pass@host`
/// with or without a scheme, to a name, an IPv4 or a bracketed IPv6
/// host, with or without a port, the password read as
/// `net::password_span` reads one (from the user's `:` to the last `@`),
/// so it may hold `@`, `/`, `:`, quotes, `%`, `#`, `?`, `;`, `,`, `=`
/// and `!`. A password with a space in it is found inside quotes (a TOML
/// value); elsewhere only the configured one, word for word, is
/// ([`Scrubber::add_exact`]). An email (`me@example.org`), `git@host:repo`
/// and an address with no password stay: there is no `user:` before the
/// `@`; nor does a link whose `user` is a scheme's word (`mailto:`,
/// `ssh:`, `git:`, `http:`, `https:`, `ftp:`, `file:`, `news:`). Other
/// text shaped `X:Y@host` that is no address may lose its `Y`
/// (`Reply-To:me@example.org`, which can't be told from a user
/// `Reply-To` with the password `me`): more taken out rather than a
/// password left in.
pub fn hide_userinfo(text: &str) -> String {
    hide_userinfo_with(text, false)
}

/// [`hide_userinfo`]; `quoted` reads `text` as a quoted value's inside,
/// so a password with spaces is found in it without quotes of its own.
fn hide_userinfo_with(text: &str, quoted: bool) -> String {
    if !text.contains('@') {
        return text.to_string();
    }
    let mut spans: Vec<std::ops::Range<usize>> = Vec::new();
    for (at, _) in text.match_indices('@') {
        if host_after(text, at + 1).is_none() {
            continue;
        }
        let line = text[..at].rfind('\n').map_or(0, |n| n + 1);
        let word = text[line..at].rfind(char::is_whitespace).map_or(line, |w| {
            let ws = text[line + w..].chars().next().map_or(1, char::len_utf8);
            line + w + ws
        });
        let mut found = password_from(text, word, at, false);
        // Inside quotes the password may hold a space: try each quote
        // before the `@` on the line, nearest first.
        if found.is_none() {
            let mut end = at;
            while let Some(q) = text[line..end].rfind(['"', '\'']) {
                let q = line + q;
                if let Some(r) = password_from(text, q + 1, at, true) {
                    found = Some(r);
                    break;
                }
                end = q;
            }
        }
        // A quoted value with no quotes of its own (a TOML string's
        // inside): the user is the space-free word before a `:`, so the
        // label in `team: alice and bob@list` is no user, and
        // `note alice:pa ss@p` finds `alice`.
        if found.is_none() && quoted {
            found = quoted_password(text, line, at);
        }
        if let Some(r) = found {
            spans.push(r);
        }
    }
    if spans.is_empty() {
        return text.to_string();
    }
    spans.sort_by_key(|r| (r.start, std::cmp::Reverse(r.end)));
    let mut merged: Vec<std::ops::Range<usize>> = Vec::new();
    for r in spans {
        match merged.last_mut() {
            Some(m) if r.start <= m.end => m.end = m.end.max(r.end),
            _ => merged.push(r),
        }
    }
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for r in merged {
        out.push_str(&text[last..r.start]);
        out.push_str(REDACTED);
        last = r.end;
    }
    out.push_str(&text[last..]);
    out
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
            // The two #243's second review found: a quote in the password,
            // and a bracketed IPv6 host with no scheme.
            (
                "via http://alice:pa'ss@proxy:3128 now",
                "via http://alice:[redacted]@proxy:3128 now",
            ),
            (
                "via alice:pass@[::1]:3128 now",
                "via alice:[redacted]@[::1]:3128 now",
            ),
            // A space in a quoted password; no port; socks.
            (
                "proxy = \"socks5h://alice:pa ss@proxy\"",
                "proxy = \"socks5h://alice:[redacted]@proxy\"",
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
            "Contact: bob@example.org, or \"Ann\" <ann@example.org>",
            "ssh://git@codevault.sh:22/org/repo.git",
            "npm i https://registry.example/@scope/pkg at 10:30 by me@example.org",
        ] {
            assert_eq!(s.scrub(plain), plain);
        }
    }

    /// A short password, known word for word, goes where it stands alone,
    /// not out of the middle of a word.
    #[test]
    fn a_short_known_password_goes_where_it_stands() {
        let mut s = Scrubber::new(["short"]);
        s.add_exact(["x", "***", "", "k!"]);
        assert_eq!(s.known(), 2, "the stand-in and blank are no password");
        assert_eq!(
            s.scrub("proxy alice:x@proxy refused bob:k!@[::1] at max"),
            "proxy alice:[redacted]@proxy refused bob:[redacted]@[::1] at max"
        );
        // Not where it stands outside an address (#243's third review).
        assert_eq!(
            s.scrub("proxy x refused k! at max"),
            "proxy x refused k! at max"
        );
        assert_eq!(
            replace_exact("a:pa ss@p in pa ss", "pa ss", "*"),
            "a:*@p in pa ss",
            "a space inside is fine"
        );
        assert_eq!(
            replace_exact("http://a:pa%20ss@p:1/", "pa%20ss", "*"),
            "http://a:*@p:1/"
        );
    }

    /// A short password that is also a word, or punctuation, takes nothing
    /// out of the log but the password (#243's third review).
    #[test]
    fn a_short_password_leaves_ordinary_text_alone() {
        let cases = [
            ("test", "the test failed", "alice:test@proxy:3128"),
            ("a", "send a request to a host", "alice:a@proxy"),
            (
                "//",
                "fetched https://example.org//path and http://proxy:3128/",
                "http://alice://@proxy:3128",
            ),
            (":", "at 10:30: done", "alice::@proxy"),
        ];
        for (pw, plain, url) in cases {
            let mut s = Scrubber::default();
            s.add_exact([pw]);
            assert_eq!(s.scrub(plain), plain, "{pw:?}");
            let out = s.scrub(&format!("{plain} via {url}"));
            assert!(out.starts_with(plain), "{pw:?}: {out}");
            assert!(out.contains("alice:[redacted]@proxy"), "{pw:?}: {out}");
        }
    }

    /// A quoted password may start or end with a space; shapes alone find
    /// it (#243's third review).
    #[test]
    fn a_quoted_password_with_a_space_at_either_end_goes() {
        let s = Scrubber::default();
        for (text, want) in [
            (
                "note = \"http://alice: pass@proxy:3128\"",
                "note = \"http://alice:[redacted]@proxy:3128\"",
            ),
            (
                "note = \"http://alice:pass @proxy:3128\"",
                "note = \"http://alice:[redacted]@proxy:3128\"",
            ),
            (
                "proxy = 'alice:  pa ss  @proxy.corp'",
                "proxy = 'alice:[redacted]@proxy.corp'",
            ),
        ] {
            assert_eq!(s.scrub(text), want, "{text}");
        }
    }

    /// A link that only looks like an address keeps its text: a scheme's
    /// word is no user.
    #[test]
    fn a_link_shaped_like_an_address_stays() {
        let s = Scrubber::default();
        for plain in [
            "mailto:bob@example.com",
            "write to MAILTO:bob@example.com today",
            "<a href=\"mailto:bob@example.com\">",
            "Reply-To: me@example.org",
            "news:alt@example.org",
        ] {
            assert_eq!(s.scrub(plain), plain);
        }
        // With no space, a header can't be told from a user and its
        // password: it goes, as `corp-user:me@proxy` would.
        assert_eq!(
            s.scrub("Reply-To:me@example.org"),
            "Reply-To:[redacted]@example.org"
        );
    }

    /// A short value from a field named as a secret goes where it stands
    /// as a word of its own, down to four characters; a placeholder never
    /// (#244).
    #[test]
    fn a_short_named_secret_goes_where_it_stands_as_a_word() {
        let mut s = Scrubber::default();
        s.add_named([
            "ab12",
            "k9z",
            "ollama",
            "sk-xxx",
            "none",
            "  ",
            "long-named-key-99",
        ]);
        assert_eq!(s.known(), 2, "too short, placeholders and blanks are left");
        assert_eq!(
            s.scrub("sent ab12 then (ab12), token=ab12; ab123 xab12 ab12_x"),
            "sent [redacted] then ([redacted]), token=[redacted]; ab123 xab12 ab12_x"
        );
        assert_eq!(
            s.scrub("ollama said none to sk-xxx"),
            "ollama said none to sk-xxx"
        );
        assert_eq!(
            s.scrub("key long-named-key-99 in a word: xlong-named-key-99"),
            "key [redacted] in a word: x[redacted]",
            "one of a key's length goes anywhere, as before"
        );
        // Merged as it was learnt.
        let mut t = Scrubber::default();
        t.merge(&s);
        assert_eq!(t.scrub("ab12 ab123"), "[redacted] ab123");
    }

    #[test]
    fn placeholders_are_no_secrets() {
        for p in [
            "ollama",
            "NONE",
            "dummy",
            "test",
            "sk-xxx",
            "sk-XXXXXXXX",
            "xxxxxxxx",
            "****",
            "sk-or-...",
            "<your key>",
            "${OPENAI_API_KEY}",
            "$GITHUB_TOKEN",
            "{{token}}",
            "your-api-key",
            "",
        ] {
            assert!(placeholder(p), "{p:?}");
        }
        for k in [
            "ab12",
            "hunter2",
            "sk-abc123",
            "x0x0",
            "p4ss",
            "$uperSecret99",
            "$ecret",
            "$3cr3t",
            "a8FzQ2pLm9-000",
            "sk_live_51Habc_xxx",
            "9f8e7d6c5b4a_****",
        ] {
            assert!(!placeholder(k), "{k:?}");
        }
    }

    #[test]
    fn a_word_is_replaced_only_where_it_stands_alone() {
        assert_eq!(replace_word("a-b a-bc a-b", "a-b", "*"), "* a-bc *");
        assert_eq!(
            replace_word("=k!= k!x", "k!", "*"),
            "=*= *x",
            "`!` ends no word"
        );
        assert_eq!(replace_word("abab", "ab", "*"), "abab");
        assert_eq!(replace_word("", "ab", "*"), "");
    }

    /// A whole quoted value's address with spaces before its `@`: the user
    /// is the word before a `:` (#244's nit). A label's `: ` with words
    /// after it is no user's; one word after it is a password that starts
    /// with a space.
    #[test]
    fn a_quoted_value_with_a_label_keeps_its_text() {
        let s = Scrubber::default();
        for (text, want) in [
            ("team: alice and bob@list", "team: alice and bob@list"),
            ("alice:pa ss@proxy.corp", "alice:[redacted]@proxy.corp"),
            ("alice: pass@proxy.corp", "alice:[redacted]@proxy.corp"),
            (
                "note alice:pa ss@proxy.corp",
                "note alice:[redacted]@proxy.corp",
            ),
            (
                "note: alice:pa ss@proxy.corp",
                "note: alice:[redacted]@proxy.corp",
            ),
        ] {
            assert_eq!(s.scrub_value(text), want, "{text}");
        }
    }

    #[test]
    fn names_that_say_secret() {
        for n in [
            "api_key",
            "GITHUB_TOKEN",
            "OPENAI_API_KEY",
            "DB_PASSWORD",
            "Authorization",
            "X-Api-Key",
            "apiKey",
            "accessToken",
            "client_secret",
            "GITHUB_PAT",
            "AUTH_TOKEN",
            "token",
            "--Auth-Token",
        ] {
            assert!(secret_name(n), "{n}");
        }
        // Names that only hold the letters of one, or say something about
        // one rather than hold it (#244's review).
        for n in [
            "PATH",
            "HOME",
            "DEBUG",
            "url",
            "GIT_AUTHOR_NAME",
            "OAUTH_PROVIDER",
            "AUTH_MODE",
            "KEYCLOAK_REALM",
            "HOTKEY",
            "author",
            "token_type",
            "PASSWORD_FILE",
            "AWS_ACCESS_KEY_ID",
            "max_tokens",
            "",
        ] {
            assert!(!secret_name(n), "{n}");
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
