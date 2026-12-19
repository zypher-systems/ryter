//! `ryter doctor` — tty, config, connections, spend catalog, Landlock.

use std::io::IsTerminal;
use std::path::Path;
use std::process::Command;

use crate::config::{self, Config};
use crate::ids::ConnectionId;
use crate::sandbox::{self, SandboxProfile};
use crate::spend::{PriceBook, Usage, format_usd};

/// One diagnostic row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    /// Short label.
    pub name: String,
    /// Outcome.
    pub status: CheckStatus,
    /// Extra text (no secrets).
    pub detail: String,
}

/// Severity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckStatus {
    /// Healthy.
    Ok,
    /// Degraded but usable.
    Warn,
    /// Will block a run.
    Fail,
    /// Still being checked: [`reach`] answers it.
    Pending,
}

impl CheckStatus {
    fn tag(self) -> &'static str {
        match self {
            Self::Ok => "ok  ",
            Self::Warn => "warn",
            Self::Fail => "fail",
            Self::Pending => "... ",
        }
    }
}

/// Full report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// Ordered checks.
    pub checks: Vec<Check>,
}

impl Report {
    /// True when any check failed.
    pub fn failed(&self) -> bool {
        self.checks.iter().any(|c| c.status == CheckStatus::Fail)
    }

    /// Plain text for the CLI / `/doctor`.
    pub fn render(&self) -> String {
        let mut s = String::from("ryter doctor\n");
        for c in &self.checks {
            s.push_str("  ");
            s.push_str(c.status.tag());
            s.push(' ');
            s.push_str(&c.name);
            if !c.detail.is_empty() {
                s.push_str("  ");
                s.push_str(&c.detail);
            }
            s.push('\n');
        }
        s
    }
}

/// Inputs for a doctor pass. No network.
pub struct DoctorOpts<'a> {
    /// `~/.ryter` (or `RYTER_HOME`).
    pub home: &'a Path,
    /// Project cwd.
    pub cwd: &'a Path,
    /// Trusted-project flag.
    pub trusted: bool,
    /// Profile that a run would apply.
    pub sandbox: SandboxProfile,
}

/// Run every check.
pub fn run(opts: DoctorOpts<'_>) -> Report {
    let mut checks = Vec::new();

    checks.push(Check {
        name: "os".into(),
        status: CheckStatus::Ok,
        detail: std::env::consts::OS.into(),
    });

    let tty = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    checks.push(Check {
        name: "tty".into(),
        status: if tty {
            CheckStatus::Ok
        } else {
            CheckStatus::Warn
        },
        detail: if tty {
            "stdin+stdout".into()
        } else {
            "not a tty (TUI needs one; use -p)".into()
        },
    });

    let home_ok = std::fs::create_dir_all(opts.home).is_ok();
    checks.push(Check {
        name: "home".into(),
        status: if home_ok {
            CheckStatus::Ok
        } else {
            CheckStatus::Fail
        },
        detail: opts.home.display().to_string(),
    });

    let cfg = match config::load_at(opts.home, Some(opts.cwd), opts.trusted) {
        Ok(c) => {
            checks.push(Check {
                name: "config".into(),
                status: CheckStatus::Ok,
                detail: "loaded".into(),
            });
            Some(c)
        }
        Err(e) => {
            checks.push(Check {
                name: "config".into(),
                status: CheckStatus::Fail,
                detail: e.to_string(),
            });
            None
        }
    };

    if let Some(cfg) = &cfg {
        connection_checks(&mut checks, cfg, opts.home);
        checks.extend(network_checks(cfg));
        spend_checks(&mut checks, cfg, opts.home);
    }

    project_trust_check(&mut checks, opts.cwd, opts.trusted);
    git_check(&mut checks);
    landlock_checks(&mut checks, opts.sandbox);

    Report { checks }
}

fn connection_checks(checks: &mut Vec<Check>, cfg: &Config, home: &Path) {
    for name in ["spacexsi", "openrouter", "anthropic", "openai"] {
        let Some(conn) = cfg.connections.get(name) else {
            checks.push(Check {
                name: format!("connection {name}"),
                status: CheckStatus::Fail,
                detail: "missing built-in".into(),
            });
            continue;
        };
        // The home the doctor was given, so a saved key is read from there
        // and nowhere else.
        let key = config::resolve_secret_in(cfg, &ConnectionId::new(name), home, |k| {
            std::env::var(k).ok()
        });
        let key_bit = match key {
            Ok(_) => "key=set".to_string(),
            Err(_) => format!(
                "key missing ({})",
                conn.env_key
                    .as_deref()
                    .or_else(|| config::well_known_env(&conn.kind))
                    .unwrap_or("-")
            ),
        };
        let status = if key_bit.starts_with("key=set") {
            CheckStatus::Ok
        } else {
            CheckStatus::Warn
        };
        let model = conn.default_model.as_deref().unwrap_or("-");
        checks.push(Check {
            name: format!("connection {name}"),
            status,
            detail: format!("{}  {model}  {key_bit}", conn.api_backend),
        });
    }
}

/// The roots trusted and the proxy in use (`crate::net`), from `cfg`'s
/// `[network]` and this process's environment. No network.
pub fn network_checks(cfg: &Config) -> Vec<Check> {
    let net = crate::net::Net::from_config(&cfg.network);
    let (roots_ok, roots) = net.roots_line();
    let (proxy_ok, proxy) = net.proxy_line();
    vec![
        Check {
            name: "tls roots".into(),
            status: if roots_ok {
                CheckStatus::Ok
            } else {
                CheckStatus::Fail
            },
            detail: roots,
        },
        Check {
            name: "proxy".into(),
            status: if proxy_ok {
                CheckStatus::Ok
            } else {
                CheckStatus::Warn
            },
            detail: proxy,
        },
    ]
}

/// The name of the row [`reach`] fills for `connection`.
pub fn reach_name(connection: &str) -> String {
    format!("reach {connection}")
}

/// The row a screen shows while [`reach`] runs.
pub fn reach_pending(connection: &str) -> Check {
    Check {
        name: reach_name(connection),
        status: CheckStatus::Pending,
        detail: "checking…".into(),
    }
}

/// How long the doctor waits on the active connection.
pub const REACH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(8);

/// One request to `connection`'s address, with the CA file and proxy in
/// `cfg` and no key: whether it answers. Any answer counts (a 401 or 404
/// still crossed the network and its TLS); what stopped it is said, with
/// what to do when the failure says. Blocks for up to [`REACH_TIMEOUT`].
pub fn reach(cfg: &Config, connection: &str) -> Check {
    let name = reach_name(connection);
    let Some(conn) = cfg.connections.get(connection) else {
        return Check {
            name,
            status: CheckStatus::Warn,
            detail: format!("no connection called {connection}"),
        };
    };
    let url = conn.base_url.trim().to_string();
    if url.is_empty() {
        return Check {
            name,
            status: CheckStatus::Warn,
            detail: "the connection has no address".into(),
        };
    }
    let net = crate::net::Net::from_config(&cfg.network);
    let via = if net.proxied() {
        " · through the proxy"
    } else {
        ""
    };
    match crate::net::reach(&net, &url, REACH_TIMEOUT) {
        Ok((status, ms)) => Check {
            name,
            status: CheckStatus::Ok,
            detail: format!("{url} answered in {ms} ms (HTTP {status}){via}"),
        },
        Err(why) => {
            let hint = crate::net::hint(&why)
                .map(|h| format!(" · {h}"))
                .unwrap_or_default();
            Check {
                name,
                status: CheckStatus::Fail,
                detail: format!("{url}: {why}{via}{hint}"),
            }
        }
    }
}

fn spend_checks(checks: &mut Vec<Check>, cfg: &Config, home: &Path) {
    let book = PriceBook::load(cfg, home);
    // The pulled catalog: what prices a model the shipped tables don't know.
    let pulled = crate::prices::load(home);
    checks.push(Check {
        name: "price catalog".into(),
        status: CheckStatus::Ok,
        detail: match (&pulled, cfg.spend.catalog) {
            (Some(c), _) => format!(
                "{} models from {} · pulled {}{}",
                c.providers.values().map(|m| m.len()).sum::<usize>(),
                if c.source.is_empty() { "the catalog" } else { &c.source },
                crate::prices::age(c.fetched),
                if cfg.spend.catalog { "" } else { " · [spend] catalog = false: not read or refreshed" }
            ),
            (None, true) => "not pulled yet · fetched once a day at launch; the shipped tables price what they know".into(),
            (None, false) => "off ([spend] catalog = false) · the shipped tables price what they know".into(),
        },
    });
    let usage = Usage {
        input_tokens: 1_000,
        output_tokens: 1_000,
        cached_tokens: 0,
        cache_write_tokens: 0,
    };
    match book.cost("grok-4.6", usage) {
        Some(v) if v > 0.0 => checks.push(Check {
            name: "spend catalog".into(),
            status: CheckStatus::Ok,
            // A check of the price table, not money spent: say what it
            // priced, or it reads as a charge in a fresh home.
            detail: format!(
                "prices a call: 1k tokens in + 1k out on grok-4.6 is {}",
                format_usd(Some(v))
            ),
        }),
        Some(_) => checks.push(Check {
            name: "spend catalog".into(),
            status: CheckStatus::Fail,
            detail: "grok-4.6 priced as $0.00".into(),
        }),
        None => checks.push(Check {
            name: "spend catalog".into(),
            status: CheckStatus::Fail,
            detail: "grok-4.6 unpriced".into(),
        }),
    }
    let unknown = book.cost("mystery-model-not-real", usage);
    let label = format_usd(unknown);
    checks.push(Check {
        name: "spend unknown".into(),
        status: if unknown.is_none() && label == "$?.??" {
            CheckStatus::Ok
        } else {
            CheckStatus::Fail
        },
        detail: format!("a model with no known price shows {label}, never $0.00"),
    });
}

fn project_trust_check(checks: &mut Vec<Check>, cwd: &Path, trusted: bool) {
    let overlay = cwd.join(".ryter");
    if !overlay.is_dir() {
        return;
    }
    if trusted {
        checks.push(Check {
            name: "project".into(),
            status: CheckStatus::Ok,
            detail: ".ryter/ trusted".into(),
        });
    } else {
        checks.push(Check {
            name: "project".into(),
            status: CheckStatus::Warn,
            detail: ".ryter/ present but untrusted (ryter trust)".into(),
        });
    }
}

fn git_check(checks: &mut Vec<Check>) {
    match Command::new("git").arg("--version").output() {
        Ok(o) if o.status.success() => {
            let v = String::from_utf8_lossy(&o.stdout);
            checks.push(Check {
                name: "git".into(),
                status: CheckStatus::Ok,
                detail: v.trim().to_string(),
            });
        }
        _ => checks.push(Check {
            name: "git".into(),
            status: CheckStatus::Warn,
            detail: "not found (undo, /changes, /commit and reviews need git)".into(),
        }),
    }
}

fn landlock_checks(checks: &mut Vec<Check>, profile: SandboxProfile) {
    let probe = sandbox::probe();
    let available = probe == "available";
    let status = if available {
        CheckStatus::Ok
    } else if profile == SandboxProfile::Off {
        CheckStatus::Warn
    } else {
        CheckStatus::Fail
    };
    checks.push(Check {
        name: "landlock".into(),
        status,
        detail: probe,
    });
    checks.push(Check {
        name: "sandbox".into(),
        status: if profile != SandboxProfile::Off && !available {
            CheckStatus::Fail
        } else {
            CheckStatus::Ok
        },
        detail: profile.as_str().into(),
    });
    let (covers, leaves) = sandbox::coverage(
        profile,
        available,
        sandbox::signal_scoping(),
        sandbox::socket_filter(),
    );
    checks.push(Check {
        name: "sandbox covers".into(),
        status: CheckStatus::Ok,
        detail: covers,
    });
    if let Some(leaves) = leaves {
        checks.push(Check {
            name: "sandbox leaves".into(),
            status: CheckStatus::Ok,
            detail: leaves,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn report_includes_builtins_and_honest_unknown_price() {
        let home = TempDir::new().unwrap();
        let cwd = TempDir::new().unwrap();
        let r = run(DoctorOpts {
            home: home.path(),
            cwd: cwd.path(),
            trusted: false,
            sandbox: SandboxProfile::Off,
        });
        let text = r.render();
        assert!(text.contains("spacexsi"), "{text}");
        assert!(text.contains("openrouter"), "{text}");
        assert!(text.contains("grok-4.6"), "{text}");
        for (name, var) in [
            ("anthropic", "ANTHROPIC_API_KEY"),
            ("openai", "OPENAI_API_KEY"),
        ] {
            assert!(text.contains(&format!("connection {name}")), "{text}");
            assert!(text.contains(var), "{text}");
        }
        assert!(text.contains("$?"), "{text}");
        assert!(text.contains("landlock"), "{text}");
        assert!(text.contains("sandbox"), "{text}");
        assert!(!text.to_lowercase().contains("xai-"));
        assert!(!r.failed(), "{text}");
    }

    /// A key saved under the doctor's home is seen (and never printed), so
    /// the report is about that home and not whatever this machine holds.
    #[test]
    fn a_saved_key_is_read_from_the_doctors_home() {
        let home = TempDir::new().unwrap();
        let cwd = TempDir::new().unwrap();
        std::fs::create_dir_all(home.path().join("keys")).unwrap();
        std::fs::write(home.path().join("keys").join("openai"), "sk-test\n").unwrap();
        let r = run(DoctorOpts {
            home: home.path(),
            cwd: cwd.path(),
            trusted: false,
            sandbox: SandboxProfile::Off,
        });
        let text = r.render();
        let row = |name: &str| {
            text.lines()
                .find(|l| l.contains(&format!("connection {name}")))
                .unwrap_or_else(|| panic!("no {name} row in {text}"))
                .to_string()
        };
        assert!(row("openai").contains("key=set"), "{text}");
        assert!(!text.contains("sk-test"), "{text}");
    }

    #[test]
    fn untrusted_project_overlay_is_a_warning() {
        let home = TempDir::new().unwrap();
        let cwd = TempDir::new().unwrap();
        std::fs::create_dir_all(cwd.path().join(".ryter")).unwrap();
        let r = run(DoctorOpts {
            home: home.path(),
            cwd: cwd.path(),
            trusted: false,
            sandbox: SandboxProfile::Off,
        });
        let text = r.render();
        assert!(text.contains("untrusted"), "{text}");
        assert!(!r.failed(), "{text}");
    }

    /// The roots and the proxy are reported, and a CA file that can't be
    /// read fails its row.
    #[test]
    fn the_network_rows_say_what_is_in_use() {
        let home = TempDir::new().unwrap();
        let cwd = TempDir::new().unwrap();
        std::fs::write(
            home.path().join("settings.toml"),
            "[network]\nca_file = \"/nowhere/ca.pem\"\nproxy = \"none\"\n",
        )
        .unwrap();
        let r = run(DoctorOpts {
            home: home.path(),
            cwd: cwd.path(),
            trusted: false,
            sandbox: SandboxProfile::Off,
        });
        let row = |n: &str| r.checks.iter().find(|c| c.name == n).cloned().unwrap();
        let roots = row("tls roots");
        assert_eq!(roots.status, CheckStatus::Fail, "{roots:?}");
        assert!(roots.detail.starts_with("bundled "), "{roots:?}");
        assert!(roots.detail.contains("CA file not used"), "{roots:?}");
        let proxy = row("proxy");
        assert_eq!(proxy.status, CheckStatus::Ok);
        assert!(proxy.detail.starts_with("off (settings)"), "{proxy:?}");
    }

    /// The active connection is reached without its key: any answer is
    /// an answer, and a refused one is said.
    #[test]
    fn the_active_connection_is_reached() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut buf = [0u8; 2048];
            let n = s.read(&mut buf).unwrap();
            let _ = s.write_all(
                b"HTTP/1.1 401 Unauthorized\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
            );
            String::from_utf8_lossy(&buf[..n]).to_string()
        });
        let mut cfg = Config::default();
        cfg.network.proxy = Some("none".into());
        let mut conn = cfg.connections["openrouter"].clone();
        conn.base_url = format!("http://127.0.0.1:{port}/v1");
        cfg.connections.insert("here".into(), conn);
        assert_eq!(reach_pending("here").status, CheckStatus::Pending);
        let c = reach(&cfg, "here");
        assert_eq!(c.status, CheckStatus::Ok, "{c:?}");
        assert!(c.detail.contains("(HTTP 401)"), "{c:?}");
        let head = seen.join().unwrap();
        assert!(
            !head.to_ascii_lowercase().contains("authorization"),
            "no key: {head}"
        );
        // Nothing listens there now.
        let c = reach(&cfg, "here");
        assert_eq!(c.status, CheckStatus::Fail, "{c:?}");
        assert!(reach(&cfg, "nowhere").detail.contains("no connection"));
    }
}
