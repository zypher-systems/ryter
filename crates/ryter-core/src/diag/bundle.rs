//! A bug report: one `.tar.gz` the user saves and sends themselves. Ryter
//! sends nothing.
//!
//! It holds the version and OS, the config with every key and token taken
//! out, the doctor's report, the recent log, the crash files, and the
//! session's transcript only when the user asked for it.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use flate2::Compression;
use flate2::write::GzEncoder;

use super::{REDACTED_NOTE, Scrubber, scrub::REDACTED};

/// The log files a report takes: the current one and the one before it.
const RECENT_LOGS: usize = 2;

/// What goes into a report.
#[derive(Debug, Clone)]
pub struct Input<'a> {
    /// `~/.ryter`.
    pub home: &'a Path,
    /// The project, for its own `.ryter/config.toml` when trusted.
    pub cwd: &'a Path,
    /// The project is trusted: its config is read, so it is in the report.
    pub trusted: bool,
    /// `tui` or `window`.
    pub program: &'a str,
    /// The doctor's report, as `ryter doctor` prints it.
    pub doctor: &'a str,
    /// The config in effect, as TOML; keys are taken out here.
    pub effective_config: Option<String>,
    /// The session's folder, when its transcript is to go in.
    pub transcript: Option<&'a Path>,
    /// Where the report is written.
    pub folder: &'a Path,
    /// Takes the user's keys out of every file.
    pub scrub: &'a Scrubber,
    /// Seconds since the Unix epoch, for the report's name.
    pub at: u64,
}

/// A report written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Saved {
    /// The `.tar.gz`.
    pub path: PathBuf,
    /// The files in it, by their names inside.
    pub files: Vec<String>,
}

/// Where a report goes when the user names no folder: `~/.ryter/bug-reports`.
pub fn default_folder(home: &Path) -> PathBuf {
    home.join("bug-reports")
}

/// Keys whose value is a secret, wherever they are in a TOML file.
fn secret_key(name: &str) -> bool {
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
        && !matches!(n.as_str(), "env_key" | "key_name" | "max_tokens" | "tokens")
}

fn redact_value(v: &mut toml::Value, all: bool, scrub: &Scrubber) {
    match v {
        toml::Value::String(s) => {
            *s = if all {
                REDACTED.to_string()
            } else {
                // A string's whole value, as if in its quotes.
                scrub.scrub_value(s)
            };
        }
        toml::Value::Array(a) => {
            // A command line's words: the one after `--api-key` or
            // `--token` is a secret whatever it looks like.
            let mut after_flag = false;
            for x in a {
                let flag = matches!(x, toml::Value::String(w) if super::scrub::secret_flag(w));
                redact_value(x, all || after_flag, scrub);
                after_flag = flag;
            }
        }
        toml::Value::Table(t) => {
            for (k, x) in t.iter_mut() {
                // A proxy's address stays, for what it says about the
                // network; its password goes, however it is written.
                if !all && k.eq_ignore_ascii_case("proxy") {
                    if let toml::Value::String(url) = x {
                        *url = scrub.scrub(&hide_proxy_password(url));
                        continue;
                    }
                }
                // An MCP server's environment and an HTTP hook's headers
                // hold tokens under any name.
                let every = all || secret_key(k) || matches!(k.as_str(), "env" | "headers");
                redact_value(x, every, scrub);
            }
        }
        _ => {}
    }
}

/// `url` with its password, if it has one, as [`REDACTED`].
fn hide_proxy_password(url: &str) -> String {
    match crate::net::password_span(url) {
        Some(r) => format!("{}{REDACTED}{}", &url[..r.start], &url[r.end..]),
        None => url.to_string(),
    }
}

/// A TOML file with every secret taken out: a value under a key that says
/// it is one (`api_key`, `token`, an MCP server's `env`, a hook's
/// `headers`), the word after a flag that names one in a command line
/// (`args = ["--api-key", "…"]`, `command = "srv --token …"`), and
/// anything shaped like a key in what is left. A file
/// that doesn't read as TOML is scrubbed line by line instead.
pub fn redact_toml(text: &str, scrub: &Scrubber) -> String {
    match text.parse::<toml::Table>() {
        Ok(t) => {
            let mut v = toml::Value::Table(t);
            redact_value(&mut v, false, scrub);
            toml::to_string(&v).unwrap_or_else(|_| redact_lines(text, scrub))
        }
        Err(_) => redact_lines(text, scrub),
    }
}

fn redact_lines(text: &str, scrub: &Scrubber) -> String {
    text.lines()
        .map(|l| match l.split_once('=') {
            Some((k, _)) if secret_key(k.trim().trim_matches('"')) => {
                format!("{k}= \"{REDACTED}\"")
            }
            _ => scrub.scrub(l),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Every line of a JSON-lines file scrubbed.
fn scrub_lines(text: &str, scrub: &Scrubber) -> String {
    let mut out: String = text
        .lines()
        .map(|l| scrub.scrub(l))
        .collect::<Vec<_>>()
        .join("\n");
    out.push('\n');
    out
}

struct Writer {
    tar: tar::Builder<GzEncoder<fs::File>>,
    root: String,
    files: Vec<String>,
}

impl Writer {
    fn add(&mut self, name: &str, text: &str) -> io::Result<()> {
        let mut h = tar::Header::new_gnu();
        h.set_size(text.len() as u64);
        h.set_mode(0o600);
        h.set_mtime(super::now_secs());
        h.set_cksum();
        self.tar
            .append_data(&mut h, format!("{}/{name}", self.root), text.as_bytes())?;
        self.files.push(name.to_string());
        Ok(())
    }
}

/// Write the report into `input.folder` as
/// `ryter-bug-report-<time>.tar.gz`, and say what is in it.
pub fn write(input: &Input<'_>) -> io::Result<Saved> {
    fs::create_dir_all(input.folder)?;
    let root = format!("ryter-bug-report-{}", super::file_stamp(input.at));
    let mut path = input.folder.join(format!("{root}.tar.gz"));
    let mut n = 2;
    while path.exists() {
        path = input.folder.join(format!("{root}-{n}.tar.gz"));
        n += 1;
    }
    let mut o = fs::OpenOptions::new();
    o.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    let file = o.open(&path)?;
    let mut w = Writer {
        tar: tar::Builder::new(GzEncoder::new(file, Compression::default())),
        root,
        files: Vec::new(),
    };
    let scrub = input.scrub;
    let logs = super::logs_dir(input.home);
    let log_files: Vec<PathBuf> = super::log::files(&logs)
        .into_iter()
        .take(RECENT_LOGS)
        .collect();
    let crashes = super::crash::files(&logs);
    let mut readme = format!(
        "Ryter bug report\n\n\
         version:  {}\n\
         program:  {}\n\
         os:       {}\n\
         written:  {}\n\
         log level: {}\n\
         transcript: {}\n\n\
         {REDACTED_NOTE}\n\n\
         Text shaped like an address with a password (`name:word@host`) may show\n\
         [redacted] where it was no password: more is taken out rather than one left in.\n",
        crate::VERSION,
        input.program,
        super::platform(),
        super::utc_stamp(input.at),
        super::log::level().as_str(),
        if input.transcript.is_some() {
            "included, as you asked"
        } else {
            "not included"
        },
    );
    if log_files.is_empty() {
        readme.push_str(
            "\nNo log: it is off. Set a log level, do what went wrong again, and save another report.\n",
        );
    }
    w.add("README.txt", &readme)?;
    w.add("doctor.txt", &scrub.scrub(input.doctor))?;
    if let Some(cfg) = &input.effective_config {
        w.add("config/effective.toml", &redact_toml(cfg, scrub))?;
    }
    let project = input.cwd.join(".ryter").join("config.toml");
    let sources = [
        ("config/config.toml", input.home.join("config.toml")),
        ("config/settings.toml", input.home.join("settings.toml")),
        ("config/mcp.toml", input.home.join("mcp.toml")),
        ("config/hooks.toml", input.home.join("hooks.toml")),
        ("config/routing.toml", input.home.join("routing.toml")),
    ];
    for (name, p) in sources {
        if let Ok(text) = fs::read_to_string(&p) {
            w.add(name, &redact_toml(&text, scrub))?;
        }
    }
    if input.trusted {
        if let Ok(text) = fs::read_to_string(&project) {
            w.add("config/project-config.toml", &redact_toml(&text, scrub))?;
        }
    }
    for p in &log_files {
        if let (Ok(text), Some(name)) = (fs::read_to_string(p), p.file_name()) {
            // Written scrubbed; scrubbed again with every key known now.
            w.add(
                &format!("logs/{}", name.to_string_lossy()),
                &scrub_lines(&text, scrub),
            )?;
        }
    }
    for p in &crashes {
        if let (Ok(text), Some(name)) = (fs::read_to_string(p), p.file_name()) {
            w.add(
                &format!("crashes/{}", name.to_string_lossy()),
                &scrub.scrub(&text),
            )?;
        }
    }
    if let Some(dir) = input.transcript {
        for name in ["meta.json", "transcript.jsonl"] {
            if let Ok(text) = fs::read_to_string(dir.join(name)) {
                w.add(&format!("session/{name}"), &scrub_lines(&text, scrub))?;
            }
        }
    }
    let files = w.files;
    w.tar.into_inner()?.finish()?;
    Ok(Saved { path, files })
}

/// Every file in the report at `path`, one after another as text: to look
/// into a report (tests, and a screen that shows what was saved).
pub fn read_all(path: &Path) -> io::Result<String> {
    use std::io::Read;
    let f = fs::File::open(path)?;
    let mut a = tar::Archive::new(flate2::read::GzDecoder::new(f));
    let mut out = String::new();
    for e in a.entries()? {
        let mut e = e?;
        out.push_str(&format!("==> {}\n", e.path()?.display()));
        e.read_to_string(&mut out)?;
        out.push('\n');
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    /// The files in a report, by their names inside, with their text.
    fn unpack(path: &Path) -> Vec<(String, String)> {
        let f = fs::File::open(path).unwrap();
        let mut a = tar::Archive::new(flate2::read::GzDecoder::new(f));
        a.entries()
            .unwrap()
            .map(|e| {
                let mut e = e.unwrap();
                let name = e.path().unwrap().to_string_lossy().into_owned();
                let mut text = String::new();
                e.read_to_string(&mut text).unwrap();
                (name, text)
            })
            .collect()
    }

    const KEY: &str = "sk-users-own-key-0123456789abcdef";

    fn home() -> tempfile::TempDir {
        let home = tempfile::tempdir().unwrap();
        fs::write(
            home.path().join("config.toml"),
            format!(
                "[connections.mine]\nkind = \"openai\"\nbase_url = \"https://example.test/v1\"\n\
                 api_key = \"{KEY}\"\nenv_key = \"MINE_API_KEY\"\n\n\
                 [mcp_servers.gh]\ncommand = \"gh-mcp\"\nenv = {{ GH = \"plain-value-here\" }}\n\n\
                 [mcp_servers.pay]\ncommand = \"pay-mcp --token cmdline-token-88\"\n\
                 args = [\"-y\", \"--api-key\", \"opaque-cli-value-77\", \"--port\", \"8080\"]\n"
            ),
        )
        .unwrap();
        fs::write(
            home.path().join("settings.toml"),
            "[logs]\nlevel = \"debug\"\n",
        )
        .unwrap();
        let logs = home.path().join("logs");
        fs::create_dir_all(&logs).unwrap();
        fs::write(logs.join("ryter.log"), "line one\n").unwrap();
        fs::write(logs.join("ryter.1.log"), "line before\n").unwrap();
        fs::write(logs.join("ryter.2.log"), "too old\n").unwrap();
        fs::write(
            logs.join("crash-20261218-101530.txt"),
            format!("Ryter crashed {KEY}\n"),
        )
        .unwrap();
        let session = home.path().join("sessions/p/s1");
        fs::create_dir_all(&session).unwrap();
        fs::write(
            session.join("transcript.jsonl"),
            format!("{{\"role\":\"user\",\"content\":\"please fix it {KEY}\"}}\n"),
        )
        .unwrap();
        fs::write(session.join("meta.json"), "{\"id\":\"s1\"}").unwrap();
        home
    }

    fn input<'a>(
        home: &'a Path,
        out: &'a Path,
        scrub: &'a Scrubber,
        transcript: Option<&'a Path>,
    ) -> Input<'a> {
        Input {
            home,
            cwd: home,
            trusted: false,
            program: "tui",
            doctor: "ryter doctor\n  ok   os  linux\n",
            effective_config: Some(format!(
                "default_connection = \"mine\"\n[connections.mine]\napi_key = \"{KEY}\"\n"
            )),
            transcript,
            folder: out,
            scrub,
            at: 1_790_878_805,
        }
    }

    #[test]
    fn a_report_without_the_transcript() {
        let home = home();
        let out = tempfile::tempdir().unwrap();
        let scrub = Scrubber::default();
        let saved = write(&input(home.path(), out.path(), &scrub, None)).unwrap();
        assert_eq!(
            saved.path,
            out.path().join("ryter-bug-report-20261001-182005.tar.gz")
        );
        let files = unpack(&saved.path);
        let names: Vec<&str> = files.iter().map(|(n, _)| n.as_str()).collect();
        let root = "ryter-bug-report-20261001-182005/";
        for want in [
            "README.txt",
            "doctor.txt",
            "config/effective.toml",
            "config/config.toml",
            "config/settings.toml",
            "logs/ryter.log",
            "logs/ryter.1.log",
            "crashes/crash-20261218-101530.txt",
        ] {
            assert!(
                names.contains(&format!("{root}{want}").as_str()),
                "{want}: {names:?}"
            );
        }
        assert!(
            !names.iter().any(|n| n.contains("ryter.2.log")),
            "recent logs only"
        );
        assert!(
            !names.iter().any(|n| n.contains("session/")),
            "no transcript unasked"
        );
        assert_eq!(saved.files.len(), names.len());
        for (name, text) in &files {
            assert!(!text.contains(KEY), "{name} holds the key: {text}");
            assert!(
                !text.contains("plain-value-here"),
                "{name}: an MCP env value"
            );
            assert!(
                !text.contains("opaque-cli-value-77") && !text.contains("cmdline-token-88"),
                "{name}: a key on an MCP server's command line: {text}"
            );
        }
        let readme = &files
            .iter()
            .find(|(n, _)| n.ends_with("README.txt"))
            .unwrap()
            .1;
        assert!(readme.contains(crate::VERSION) && readme.contains("transcript: not included"));
        let cfg = &files
            .iter()
            .find(|(n, _)| n.ends_with("config/config.toml"))
            .unwrap()
            .1;
        assert!(
            cfg.contains("MINE_API_KEY"),
            "an env var's name is no secret: {cfg}"
        );
        assert!(cfg.contains("https://example.test/v1"));
        assert!(
            cfg.contains("pay-mcp --token") && cfg.contains("8080"),
            "the command line stays, less its key: {cfg}"
        );
    }

    #[test]
    fn a_report_with_the_transcript_scrubbed() {
        let home = home();
        let out = tempfile::tempdir().unwrap();
        let scrub = Scrubber::new([KEY]);
        let session = home.path().join("sessions/p/s1");
        let saved = write(&input(home.path(), out.path(), &scrub, Some(&session))).unwrap();
        let files = unpack(&saved.path);
        let t = files
            .iter()
            .find(|(n, _)| n.ends_with("session/transcript.jsonl"))
            .expect("the transcript, as asked");
        assert!(t.1.contains("please fix it [redacted]"), "{}", t.1);
        assert!(files.iter().any(|(n, _)| n.ends_with("session/meta.json")));
        for (name, text) in &files {
            assert!(!text.contains(KEY), "{name}");
        }
        let readme = &files
            .iter()
            .find(|(n, _)| n.ends_with("README.txt"))
            .unwrap()
            .1;
        assert!(readme.contains("transcript: included"));
        // A second report the same second doesn't overwrite the first.
        let again = write(&input(home.path(), out.path(), &scrub, None)).unwrap();
        assert_ne!(again.path, saved.path);
    }

    /// A proxy's password goes from both config files and the log, however
    /// it is written: holding `@` or `/`, or with no scheme (#243's
    /// review). The scrubber knows none of them word for word, as a
    /// password shorter than a key's least is not known.
    #[test]
    fn a_proxy_password_goes_from_the_config_and_the_log() {
        let cases = [
            (
                "http://user:p@ss@proxy:3128",
                "p@ss",
                "http://user:[redacted]@proxy:3128",
            ),
            (
                "http://user:pa/ss@proxy:3128",
                "pa/ss",
                "http://user:[redacted]@proxy:3128",
            ),
            (
                "user:password@proxy:3128",
                "password",
                "user:[redacted]@proxy:3128",
            ),
            // A space at either end of the password, in quotes (#243's
            // third review).
            (
                "http://alice: pass@proxy:3128",
                " pass",
                "http://alice:[redacted]@proxy:3128",
            ),
            (
                "alice:pass @proxy:3128",
                "pass ",
                "alice:[redacted]@proxy:3128",
            ),
        ];
        for (url, password, shown) in cases {
            // Shapes alone find a password with a space only in quotes.
            let said = if password.contains(' ') {
                format!("proxy = \"{url}\" refused the tunnel")
            } else {
                format!("proxy {url} refused the tunnel")
            };
            let home = tempfile::tempdir().unwrap();
            fs::write(
                home.path().join("config.toml"),
                format!("[network]\nproxy = \"{url}\"\n"),
            )
            .unwrap();
            let logs = home.path().join("logs");
            let scrub = Scrubber::default();
            let log = super::super::log::Log::new(
                &logs,
                super::super::log::Level::Debug,
                scrub.clone(),
                "test",
            );
            log.write(super::super::log::Level::Warn, "net", &said)
                .unwrap();
            // The log as written, before any report scrubs it again.
            let written = fs::read_to_string(super::super::log::current_path(&logs)).unwrap();
            assert!(!written.contains(password), "{url}: the log: {written}");
            assert!(written.contains(shown), "{url}: the log: {written}");
            let out = tempfile::tempdir().unwrap();
            let mut inp = input(home.path(), out.path(), &scrub, None);
            inp.effective_config = Some(format!(
                "default_connection = \"mine\"\n[network]\nproxy = \"{url}\"\n"
            ));
            let saved = write(&inp).unwrap();
            let files = unpack(&saved.path);
            for want in [
                "config/config.toml",
                "config/effective.toml",
                "logs/ryter.log",
            ] {
                let (name, text) = files
                    .iter()
                    .find(|(n, _)| n.ends_with(want))
                    .unwrap_or_else(|| panic!("{want}: {files:?}"));
                assert!(!text.contains(password), "{url}: {name} holds it: {text}");
                assert!(text.contains(shown), "{url}: {name}: {text}");
            }
        }
    }

    /// The password, any run of four of its characters, or (shorter than
    /// four) the password standing as a word of its own, in `out` when it
    /// was not in `plain` (the same text with no address in it).
    fn leaked(out: &str, pw: &str, plain: &str) -> Option<String> {
        let chars: Vec<char> = pw.chars().collect();
        if chars.len() < 4 {
            // Anywhere it stands as a word of its own, not only where the
            // log takes it out (in an address): a leak elsewhere counts.
            let word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
            let open = word(chars.first().copied());
            let close = word(chars.last().copied());
            let alone = out.match_indices(pw).any(|(i, _)| {
                let end = i + pw.len();
                !((open && word(out[..i].chars().next_back()))
                    || (close && word(out[end..].chars().next())))
            });
            return alone.then(|| pw.to_string());
        }
        chars
            .windows(4)
            .map(|w| w.iter().collect::<String>())
            .find(|run| out.contains(run.as_str()) && !plain.contains(run.as_str()))
    }

    /// Every proxy address `check_proxy` reads, and the ones it refuses,
    /// with passwords made to slip past a pattern: none of the password
    /// (nor four of its characters in a row) is left in a log line, in an
    /// error, or in a bug report's `config/config.toml` and
    /// `config/effective.toml` (#243's review). Twice: with the configured
    /// password known word for word, as a session has it, and with the
    /// shapes alone, for an address that isn't the configured one.
    #[test]
    fn no_proxy_password_survives_in_any_form() {
        use super::super::log::{Level, Log};
        let schemes = ["http://", "https://", "socks5://", "socks5h://", ""];
        let hosts = ["10.0.0.1", "proxy.corp", "[::1]", "[2001:db8::7]"];
        let ports = ["", ":3128"];
        let passwords = [
            "pa'ss",
            "p@ss",
            "pa/ss",
            "p:ss",
            "p%40ss",
            "pa ss",
            "pa#ss",
            "p?ss",
            "x",
            "pässword",
            "p;s,s=!",
            "pa\"ss",
            "a@b:c/d",
            // Spaces at either end (#243's third review).
            " pass",
            "pass ",
        ];
        let plain = "proxy  refused the tunnel; via  (as typed: proxy = \"\")";
        let mut table = Vec::new();
        for scheme in schemes {
            for host in hosts {
                for port in ports {
                    for pw in passwords {
                        let url = format!("{scheme}alice:{pw}@{host}{port}");
                        let read = crate::net::check_proxy(&url);
                        table.push(format!(
                            "{url:45} {}",
                            if read.is_ok() { "read" } else { "refused" }
                        ));
                        // Every form it may be printed in: as typed, and as
                        // a URL prints it (`pa%20ss`).
                        let printed = crate::net::check_proxy(&url)
                            .ok()
                            .flatten()
                            .and_then(|u| reqwest::Url::parse(&u).ok())
                            .map(|u| u.to_string())
                            .unwrap_or_else(|| url.clone());
                        let mut forms = crate::net::proxy_passwords(&url);
                        forms.push(pw.to_string());
                        let check = |what: &str, out: &str| {
                            for f in &forms {
                                if let Some(run) = leaked(out, f, plain) {
                                    panic!("{url}: {what} leaks {run:?}: {out}");
                                }
                            }
                        };
                        // The errors: check_proxy's, and the network
                        // settings' line in the doctor.
                        if let Err(e) = &read {
                            check("check_proxy's error", e);
                        }
                        let net = crate::net::Net::build(
                            &crate::config::NetworkConfig {
                                proxy: Some(url.clone()),
                                ..Default::default()
                            },
                            &crate::net::ProcessEnv::default(),
                            None,
                        );
                        check("the doctor's proxy line", &net.proxy_line().1);
                        let text = format!(
                            "proxy {url} refused the tunnel; via {printed} (as typed: proxy = \"{url}\")"
                        );
                        let mut known = Scrubber::default();
                        known.add_exact(crate::net::proxy_passwords(&url));
                        let spaced = pw.contains(' ');
                        for (who, scrub) in [("known", &known), ("shapes", &Scrubber::default())] {
                            let log = Log::new(
                                Path::new("/nonexistent"),
                                Level::Debug,
                                scrub.clone(),
                                "t",
                            );
                            let line = log.line(0, Level::Warn, "net", &text);
                            // Shapes alone: a password with a space is found
                            // in quotes only; the configured one everywhere.
                            if who == "shapes" && spaced {
                                let quoted =
                                    log.line(0, Level::Warn, "net", &format!("proxy = \"{url}\""));
                                check("the log line (shapes, quoted)", &quoted);
                                continue;
                            }
                            check(&format!("the log line ({who})"), &line);
                        }
                    }
                }
            }
        }
        // The bug report: the address in config.toml, as the configured
        // proxy and hand-written under another key, and in the effective
        // config, for one of each scheme and host with every password.
        for scheme in schemes {
            for host in hosts {
                for pw in passwords {
                    let url = format!("{scheme}alice:{pw}@{host}:3128");
                    let quoted = toml::Value::String(url.clone()).to_string();
                    let home = tempfile::tempdir().unwrap();
                    fs::write(
                        home.path().join("config.toml"),
                        format!(
                            "[network]\nproxy = {quoted}\n\n[mcp_servers.up]\ncommand = \"srv\"\nargs = [\"--upstream\", {quoted}]\nnote = {quoted}\n"
                        ),
                    )
                    .unwrap();
                    let mut known = Scrubber::default();
                    known.add_exact(crate::net::proxy_passwords(&url));
                    let mut forms = crate::net::proxy_passwords(&url);
                    forms.push(pw.to_string());
                    for (who, scrub) in [("known", known), ("shapes", Scrubber::default())] {
                        let out = tempfile::tempdir().unwrap();
                        let mut inp = input(home.path(), out.path(), &scrub, None);
                        inp.effective_config = Some(format!("[network]\nproxy = {quoted}\n"));
                        let saved = write(&inp).unwrap();
                        let files = unpack(&saved.path);
                        for want in ["config/config.toml", "config/effective.toml"] {
                            let (name, text) = files
                                .iter()
                                .find(|(n, _)| n.ends_with(want))
                                .unwrap_or_else(|| panic!("{want}: {files:?}"));
                            for f in &forms {
                                if let Some(run) = leaked(
                                    text,
                                    f,
                                    "[network]\nproxy = \nargs = srv --upstream note",
                                ) {
                                    panic!("{url} ({who}): {name} leaks {run:?}: {text}");
                                }
                            }
                            assert!(text.contains(host), "{url}: the host stays: {text}");
                        }
                    }
                }
            }
        }
        assert_eq!(table.len(), 5 * 4 * 2 * passwords.len());
        assert!(table.iter().any(|l| l.ends_with(" read")));
        assert!(table.iter().any(|l| l.ends_with(" refused")));
    }

    #[test]
    fn toml_is_redacted_by_key_and_by_shape() {
        let scrub = Scrubber::default();
        let text = "api_key = \"abc12345\"\nnote = \"ghp_abcdefghijklmnopqrstuvwxyz\"\n\
                    max_tokens = 5\n[[hooks]]\nurl = \"https://h.test\"\nheaders = { X = \"y-secret\" }\n";
        let out = redact_toml(text, &scrub);
        assert!(
            !out.contains("abc12345") && !out.contains("ghp_") && !out.contains("y-secret"),
            "{out}"
        );
        assert!(
            out.contains("max_tokens = 5") && out.contains("https://h.test"),
            "{out}"
        );
        // A key on a server's command line, in any shape.
        let mcp = "[servers.stripe]\ncommand = \"npx\"\n\
                   args = [\"-y\", \"@stripe/mcp\", \"--api-key\", \"sk_live_51Habcdefghijklmnop\", \"--x\", \"abc\"]\n\
                   [servers.other]\ncommand = \"server --token abcdef123456\"\nargs = [\"--secret\", \"tiny\"]\n";
        let out = redact_toml(mcp, &scrub);
        for gone in ["sk_live_", "abcdef123456", "tiny"] {
            assert!(!out.contains(gone), "{gone}: {out}");
        }
        assert!(
            out.contains("@stripe/mcp") && out.contains("--api-key") && out.contains("\"abc\""),
            "{out}"
        );
        // Not TOML: line by line.
        let broken = "api_key = abc12345 [\nother = sk-ant-api03-aaaaaaaaaaaaaaaaaaaaaaa";
        let out = redact_toml(broken, &scrub);
        assert!(
            !out.contains("abc12345") && !out.contains("sk-ant"),
            "{out}"
        );
    }
}
