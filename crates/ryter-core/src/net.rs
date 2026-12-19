//! Every outbound HTTP client Ryter builds, from one place: the providers,
//! model lists, `web_fetch` and `web_search`, `check_package`, update
//! checks, the models.dev catalog, HTTP hooks and the product's readiness
//! probe all start from [`client`] or [`blocking`].
//!
//! What a corporate network needs is laid on here (#222):
//! - **Trust.** The roots bundled with Ryter (webpki-roots), plus the
//!   system's store read by `rustls-native-certs` (pure Rust, so the musl
//!   build stays static; `SSL_CERT_FILE` / `SSL_CERT_DIR` replace the store
//!   when set, as OpenSSL reads them), plus a CA file named in settings
//!   (`[network] ca_file`). A root that rustls can't read is skipped and
//!   counted, never fatal.
//! - **Proxy.** With nothing set, `HTTPS_PROXY`, `HTTP_PROXY`, `ALL_PROXY`
//!   and `NO_PROXY` are read as reqwest reads them. A proxy in settings
//!   (`[network] proxy`) wins over them, `none` turns every proxy off, and
//!   `[network] no_proxy` replaces `NO_PROXY`. Loopback (a local runtime)
//!   never goes through a proxy, whatever the lists say.
//!
//! Nothing here sends anything anywhere: [`reach`] is the doctor's own
//! request to the active connection, made when the doctor is opened.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::{Duration, Instant};

use crate::config::NetworkConfig;

/// The word that turns every proxy off, the environment's too.
pub const PROXY_OFF: &str = "none";

/// The words read as [`PROXY_OFF`].
const OFF_WORDS: [&str; 4] = ["none", "off", "direct", "no"];

/// The proxy variables, read once when the settings are applied. Taken as
/// a value, so a test says what the environment holds instead of reading
/// the machine's.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProcessEnv {
    /// `HTTPS_PROXY` / `https_proxy`.
    pub https_proxy: Option<String>,
    /// `HTTP_PROXY` / `http_proxy`.
    pub http_proxy: Option<String>,
    /// `ALL_PROXY` / `all_proxy`.
    pub all_proxy: Option<String>,
    /// `NO_PROXY` / `no_proxy`.
    pub no_proxy: Option<String>,
}

fn first_env(names: &[&str]) -> Option<String> {
    names
        .iter()
        .find_map(|n| std::env::var(n).ok())
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

impl ProcessEnv {
    /// This process's variables, as reqwest reads them.
    pub fn read() -> Self {
        Self {
            https_proxy: first_env(&["HTTPS_PROXY", "https_proxy"]),
            http_proxy: first_env(&["HTTP_PROXY", "http_proxy"]),
            all_proxy: first_env(&["ALL_PROXY", "all_proxy"]),
            no_proxy: first_env(&["NO_PROXY", "no_proxy"]),
        }
    }

    fn any_proxy(&self) -> bool {
        self.https_proxy.is_some() || self.http_proxy.is_some() || self.all_proxy.is_some()
    }
}

/// Trusted roots read from one place, each already accepted by rustls.
#[derive(Clone, Default)]
pub struct Roots {
    certs: Vec<reqwest::Certificate>,
    /// Where they came from, in a few words.
    pub source: String,
    /// Roots rustls couldn't read, left out.
    pub skipped: usize,
    /// What went wrong reading them, when something did.
    pub problem: Option<String>,
}

impl std::fmt::Debug for Roots {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Roots")
            .field("count", &self.certs.len())
            .field("source", &self.source)
            .field("skipped", &self.skipped)
            .field("problem", &self.problem)
            .finish()
    }
}

impl Roots {
    /// How many roots were taken.
    pub fn count(&self) -> usize {
        self.certs.len()
    }

    /// `ders`, keeping those rustls accepts as a root: reqwest refuses to
    /// build a client at all over one it can't read.
    fn from_ders<'a>(source: String, ders: impl IntoIterator<Item = &'a [u8]>) -> Self {
        let mut out = Self {
            source,
            ..Self::default()
        };
        for der in ders {
            let mut probe = rustls::RootCertStore::empty();
            let owned = rustls::pki_types::CertificateDer::from(der.to_vec());
            if probe.add(owned).is_ok() {
                if let Ok(c) = reqwest::Certificate::from_der(der) {
                    out.certs.push(c);
                    continue;
                }
            }
            out.skipped += 1;
        }
        out
    }
}

/// The roots bundled with Ryter (Mozilla's, through webpki-roots).
pub fn bundled_count() -> usize {
    webpki_roots::TLS_SERVER_ROOTS.len()
}

/// The system's store, read once a process: it does not change under a
/// running Ryter, and reading it can take a moment on macOS.
pub fn system_roots() -> Arc<Roots> {
    static SYSTEM: OnceLock<Arc<Roots>> = OnceLock::new();
    SYSTEM
        .get_or_init(|| {
            let source = match (first_env(&["SSL_CERT_FILE"]), first_env(&["SSL_CERT_DIR"])) {
                (Some(f), _) => format!("SSL_CERT_FILE {f}"),
                (None, Some(d)) => format!("SSL_CERT_DIR {d}"),
                (None, None) => "system store".to_string(),
            };
            let loaded = rustls_native_certs::load_native_certs();
            let mut roots = Roots::from_ders(source, loaded.certs.iter().map(|c| c.as_ref()));
            if let Some(e) = loaded.errors.first() {
                roots.problem = Some(e.to_string());
            }
            Arc::new(roots)
        })
        .clone()
}

/// `~/` at the start of a path is the home folder, as a shell reads it.
pub fn expand_home(path: &str) -> PathBuf {
    let path = path.trim();
    match path.strip_prefix("~/") {
        Some(rest) => dirs::home_dir().map_or_else(|| PathBuf::from(path), |h| h.join(rest)),
        None if path == "~" => dirs::home_dir().unwrap_or_else(|| PathBuf::from(path)),
        None => PathBuf::from(path),
    }
}

/// The certificates in a CA file: PEM (one or many), or a single DER
/// certificate. `Err` says why none could be used, in the words both
/// screens show.
pub fn read_ca_file(path: &Path) -> Result<Roots, String> {
    use rustls::pki_types::pem::PemObject;
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let source = format!("CA file {}", path.display());
    let roots = if bytes.windows(11).any(|w| w == b"-----BEGIN ") {
        let ders: Vec<Vec<u8>> = rustls::pki_types::CertificateDer::pem_slice_iter(&bytes)
            .filter_map(std::result::Result::ok)
            .map(|c| c.as_ref().to_vec())
            .collect();
        Roots::from_ders(source, ders.iter().map(Vec::as_slice))
    } else {
        Roots::from_ders(source, [bytes.as_slice()])
    };
    if roots.count() == 0 {
        return Err(format!(
            "{} holds no certificate Ryter can use (PEM or DER)",
            path.display()
        ));
    }
    Ok(roots)
}

/// What a proxy set up here always skips: this machine, by name and by
/// its loopback addresses.
const LOOPBACK: &str = "localhost,127.0.0.0/8,::1";

/// A proxy as typed, made whole: a bare `host:port` is `http://host:port`,
/// any of `none`, `off`, `direct` is [`PROXY_OFF`], and empty is none set.
/// `Err` says what is wrong, in the words both screens show.
pub fn check_proxy(raw: &str) -> Result<Option<String>, String> {
    let v = raw.trim();
    if v.is_empty() {
        return Ok(None);
    }
    if OFF_WORDS.contains(&v.to_ascii_lowercase().as_str()) {
        return Ok(Some(PROXY_OFF.into()));
    }
    let full = if v.contains("://") {
        v.to_string()
    } else {
        format!("http://{v}")
    };
    let shown = shown_proxy(v);
    let url = reqwest::Url::parse(&full)
        .map_err(|e| hide_password(&format!("The proxy {shown} doesn't read: {e}."), v))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(format!(
            "The proxy is an http:// or https:// address (not {}://), or none.",
            url.scheme()
        ));
    }
    if url.host_str().is_none_or(str::is_empty) {
        return Err(format!("The proxy {shown} names no host."));
    }
    reqwest::Proxy::all(full.as_str())
        .map_err(|e| hide_password(&format!("The proxy {shown} doesn't read: {e}."), v))?;
    Ok(Some(full))
}

/// A `no_proxy` list as typed, tidied: hosts, domains (`.corp.example`),
/// addresses and ranges, separated by commas or spaces. Empty is none set.
pub fn tidy_no_proxy(raw: &str) -> Option<String> {
    let parts: Vec<&str> = raw
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|p| !p.is_empty())
        .collect();
    (!parts.is_empty()).then(|| parts.join(","))
}

/// Where a proxy address's password is, as a byte range: the text between
/// the first `:` and the last `@` of its user part. It is found in the text
/// as written, so an address with no scheme (`user:pass@proxy:3128`, which
/// reqwest reads as `http://`) or one that doesn't parse is covered too.
/// The last `@` anywhere after the scheme ends the user part, so a
/// password holding `@` or `/` (`p@ss`, `pa/ss`) is taken whole: a proxy
/// address has no path to hold one.
pub(crate) fn password_span(url: &str) -> Option<std::ops::Range<usize>> {
    let start = url.find("://").map_or(0, |i| i + 3);
    let rest = &url[start..];
    let at = rest.rfind('@')?;
    let colon = rest[..at].find(':')?;
    Some(start + colon + 1..start + at)
}

/// A proxy address for a screen: a password in it is never shown.
pub fn shown_proxy(url: &str) -> String {
    let url = url.trim_end_matches('/');
    match password_span(url) {
        Some(r) => format!("{}***{}", &url[..r.start], &url[r.end..]),
        None => url.to_string(),
    }
}

/// A proxy row as typed over one [`shown_proxy`] gave: a password still
/// `***` is `saved`'s, so editing the host or port keeps it. Anything else
/// is `typed` as it is.
pub fn restore_password(typed: &str, saved: Option<&str>) -> String {
    let (Some(t), Some(saved)) = (password_span(typed), saved) else {
        return typed.to_string();
    };
    match password_span(saved) {
        Some(r) if &typed[t.clone()] == "***" => {
            format!("{}{}{}", &typed[..t.start], &saved[r], &typed[t.end..])
        }
        _ => typed.to_string(),
    }
}

/// `text` with `url`'s password (if it has one) put as `***`, in each
/// form [`proxy_passwords`] gives: for an error that may quote the address
/// it is about.
fn hide_password(text: &str, url: &str) -> String {
    proxy_passwords(url).iter().fold(text.to_string(), |t, pw| {
        crate::diag::scrub::replace_exact(&t, pw, "***")
    })
}

/// A proxy address's password in each form it may be seen in: as written
/// ([`password_span`]), as a URL prints it (`pa ss` as `pa%20ss`), and
/// with its `%`-escapes read (`p%40ss` as `p@ss`). None for an address
/// without one, or with the screens' `***` stand-in. For the log and a
/// bug report to take out word for word, however short.
pub fn proxy_passwords(url: &str) -> Vec<String> {
    let url = url.trim();
    let Some(r) = password_span(url) else {
        return Vec::new();
    };
    let raw = &url[r];
    if raw.is_empty() || raw == "***" {
        return Vec::new();
    }
    let mut out = vec![raw.to_string()];
    let full = if url.contains("://") {
        url.to_string()
    } else {
        format!("http://{url}")
    };
    if let Some(p) = reqwest::Url::parse(&full)
        .ok()
        .and_then(|u| u.password().map(str::to_string))
    {
        out.push(p);
    }
    for p in out.clone() {
        out.push(percent_decoded(&p));
    }
    out.sort();
    out.dedup();
    out.retain(|p| !p.is_empty());
    out
}

/// `text` with each `%XX` escape read as its byte.
fn percent_decoded(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        if b[i] == b'%' && i + 2 < b.len() {
            if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Every proxy password Ryter may be given: the settings' (`proxy`), and
/// the environment's (`HTTPS_PROXY`, `HTTP_PROXY`, `ALL_PROXY`), each in
/// every form [`proxy_passwords`] gives.
pub fn proxy_secrets(proxy: Option<&str>, env: &ProcessEnv) -> Vec<String> {
    [
        proxy,
        env.https_proxy.as_deref(),
        env.http_proxy.as_deref(),
        env.all_proxy.as_deref(),
    ]
    .into_iter()
    .flatten()
    .flat_map(proxy_passwords)
    .collect()
}

#[derive(Clone)]
enum ProxyPlan {
    /// No proxy set here or in the environment's variables: reqwest's own
    /// reading, which is of those same proxy variables alone (`HTTPS_PROXY`,
    /// `HTTP_PROXY`, `ALL_PROXY`, `NO_PROXY`), so the requests go direct.
    Environment,
    /// `none`: every request goes direct.
    Off,
    /// The proxies to use, in the order they are tried.
    Use(Vec<reqwest::Proxy>),
}

/// What every client is built with: the roots and the proxy.
#[derive(Clone)]
pub struct Net {
    /// The system's store, when it is read.
    pub system: Option<Arc<Roots>>,
    /// The CA file named in settings: its roots, or why it can't be used.
    pub ca_file: Option<Result<Roots, String>>,
    plan: ProxyPlan,
    /// The proxy in use, in words (a password hidden).
    pub proxy_text: String,
    /// A proxy setting that doesn't read, left out.
    pub proxy_problem: Option<String>,
}

impl std::fmt::Debug for Net {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Net")
            .field("system", &self.system)
            .field("ca_file", &self.ca_file)
            .field("proxy_text", &self.proxy_text)
            .finish_non_exhaustive()
    }
}

impl Net {
    /// From the settings, with `env`'s proxy variables and `system`'s
    /// roots (`None` reads no store).
    pub fn build(cfg: &NetworkConfig, env: &ProcessEnv, system: Option<Arc<Roots>>) -> Self {
        let ca_file = cfg
            .ca_file
            .as_deref()
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(|p| read_ca_file(&expand_home(p)));
        let no_proxy_set = cfg.no_proxy.as_deref().and_then(tidy_no_proxy);
        let mut proxy_problem = None;
        let set = match cfg.proxy.as_deref().map(check_proxy) {
            Some(Ok(p)) => p,
            Some(Err(e)) => {
                proxy_problem = Some(e);
                None
            }
            None => None,
        };
        let no_proxy = no_proxy_set.clone().or_else(|| env.no_proxy.clone());
        // A proxy Ryter sets up never takes loopback: a local runtime is
        // asked directly, whatever list the user named.
        let with_loopback = match no_proxy.as_deref() {
            Some(n) => format!("{n},{LOOPBACK}"),
            None => LOOPBACK.to_string(),
        };
        let bypass = || reqwest::NoProxy::from_string(&with_loopback);
        let except = no_proxy
            .as_deref()
            .map(|n| format!(" · not for {n}"))
            .unwrap_or_default();
        let (plan, proxy_text) = match set.as_deref() {
            Some(PROXY_OFF) => (
                ProxyPlan::Off,
                "off (settings): every request goes direct".to_string(),
            ),
            Some(url) => match reqwest::Proxy::all(url) {
                Ok(p) => (
                    ProxyPlan::Use(vec![p.no_proxy(bypass())]),
                    format!("{} (settings){except}", shown_proxy(url)),
                ),
                Err(e) => {
                    proxy_problem = Some(hide_password(&e.to_string(), url));
                    (ProxyPlan::Environment, "none (direct)".to_string())
                }
            },
            // No proxy in settings: the environment's proxies, made here so
            // the list they skip is the settings' `no_proxy` (else
            // `NO_PROXY`), with loopback always.
            None if env.any_proxy() => {
                let mut list = Vec::new();
                let mut said = Vec::new();
                let mut add =
                    |url: &Option<String>,
                     name: &str,
                     make: fn(&str) -> reqwest::Result<reqwest::Proxy>| {
                        if let Some(u) = url {
                            match make(u) {
                                Ok(p) => {
                                    list.push(p.no_proxy(bypass()));
                                    said.push(format!("{} ({name})", shown_proxy(u)));
                                }
                                Err(e) => {
                                    proxy_problem = Some(hide_password(&format!("{name}: {e}"), u));
                                }
                            }
                        }
                    };
                add(&env.https_proxy, "HTTPS_PROXY", |u| {
                    reqwest::Proxy::https(u)
                });
                add(&env.http_proxy, "HTTP_PROXY", |u| reqwest::Proxy::http(u));
                add(&env.all_proxy, "ALL_PROXY", |u| reqwest::Proxy::all(u));
                let text = if said.is_empty() {
                    "none (direct)".to_string()
                } else {
                    format!("{}{except}", said.join(" · "))
                };
                (ProxyPlan::Use(list), text)
            }
            None => (ProxyPlan::Environment, "none (direct)".to_string()),
        };
        Self {
            system,
            ca_file,
            plan,
            proxy_text,
            proxy_problem,
        }
    }

    /// From the settings, this process's environment and the system store.
    pub fn from_config(cfg: &NetworkConfig) -> Self {
        Self::build(cfg, &ProcessEnv::read(), Some(system_roots()))
    }

    /// Whether requests go through a proxy.
    pub fn proxied(&self) -> bool {
        match &self.plan {
            ProxyPlan::Off => false,
            ProxyPlan::Use(l) => !l.is_empty(),
            ProxyPlan::Environment => self.proxy_text != "none (direct)",
        }
    }

    fn extra_roots(&self) -> impl Iterator<Item = &reqwest::Certificate> {
        let system = self.system.iter().flat_map(|r| r.certs.iter());
        let file = self
            .ca_file
            .iter()
            .filter_map(|r| r.as_ref().ok())
            .flat_map(|r| r.certs.iter());
        system.chain(file)
    }

    /// `b` with these roots and this proxy.
    pub fn apply_async(&self, mut b: reqwest::ClientBuilder) -> reqwest::ClientBuilder {
        for c in self.extra_roots() {
            b = b.add_root_certificate(c.clone());
        }
        match &self.plan {
            ProxyPlan::Environment => b,
            ProxyPlan::Off => b.no_proxy(),
            ProxyPlan::Use(list) => list.iter().fold(b.no_proxy(), |b, p| b.proxy(p.clone())),
        }
    }

    /// [`Self::apply_async`], for a blocking client.
    pub fn apply_blocking(
        &self,
        mut b: reqwest::blocking::ClientBuilder,
    ) -> reqwest::blocking::ClientBuilder {
        for c in self.extra_roots() {
            b = b.add_root_certificate(c.clone());
        }
        match &self.plan {
            ProxyPlan::Environment => b,
            ProxyPlan::Off => b.no_proxy(),
            ProxyPlan::Use(list) => list.iter().fold(b.no_proxy(), |b, p| b.proxy(p.clone())),
        }
    }

    /// The roots in use, in a line: whether all is well, and the counts.
    pub fn roots_line(&self) -> (bool, String) {
        let mut parts = vec![format!("bundled {}", bundled_count())];
        let mut ok = true;
        if let Some(s) = &self.system {
            let mut p = format!("{} {}", s.source, s.count());
            if s.skipped > 0 {
                p.push_str(&format!(" ({} unreadable, left out)", s.skipped));
            }
            if s.count() == 0 {
                if let Some(why) = &s.problem {
                    p.push_str(&format!(" ({why})"));
                }
            }
            parts.push(p);
        }
        match &self.ca_file {
            Some(Ok(r)) => {
                let mut p = format!("{} {}", r.source, r.count());
                if r.skipped > 0 {
                    p.push_str(&format!(" ({} unreadable, left out)", r.skipped));
                }
                parts.push(p);
            }
            Some(Err(why)) => {
                ok = false;
                parts.push(format!("CA file not used: {why}"));
            }
            None => parts.push("no CA file".into()),
        }
        (ok, parts.join(" · "))
    }

    /// The proxy in use, in a line: whether all is well, and what it is.
    pub fn proxy_line(&self) -> (bool, String) {
        match &self.proxy_problem {
            Some(why) => (
                false,
                format!("{} · the setting is left out: {why}", self.proxy_text),
            ),
            None => (true, self.proxy_text.clone()),
        }
    }
}

static CURRENT: RwLock<Option<Arc<Net>>> = RwLock::new(None);
static GENERATION: AtomicU64 = AtomicU64::new(0);

/// Apply the settings to every client built from here on. A provider
/// already made rebuilds its client before its next request
/// ([`generation`]).
pub fn configure(cfg: &NetworkConfig) {
    // The log takes the new proxy's password out from now, however short;
    // an earlier one stays known.
    crate::diag::log::add_exact_secrets(proxy_secrets(cfg.proxy.as_deref(), &ProcessEnv::read()));
    let net = Arc::new(Net::from_config(cfg));
    if let Ok(mut cur) = CURRENT.write() {
        *cur = Some(net);
    }
    GENERATION.fetch_add(1, Ordering::AcqRel);
}

/// What clients are built with now: the settings applied last, or none
/// set (the environment's proxy and the system's store) before any are.
pub fn current() -> Arc<Net> {
    if let Some(n) = CURRENT.read().ok().and_then(|c| c.clone()) {
        return n;
    }
    let net = Arc::new(Net::from_config(&NetworkConfig::default()));
    if let Ok(mut cur) = CURRENT.write() {
        return cur.get_or_insert(net).clone();
    }
    net
}

/// Bumped each time [`configure`] runs: a client kept for long compares it
/// to know it is out of date.
pub fn generation() -> u64 {
    GENERATION.load(Ordering::Acquire)
}

/// An async client builder with the network settings applied.
pub fn client() -> reqwest::ClientBuilder {
    current().apply_async(reqwest::Client::builder())
}

/// A blocking client builder with the network settings applied.
pub fn blocking() -> reqwest::blocking::ClientBuilder {
    current().apply_blocking(reqwest::blocking::Client::builder())
}

/// An error and every cause under it, so a certificate or proxy failure
/// is said, not only "error sending request".
pub fn describe(e: &(dyn std::error::Error + 'static)) -> String {
    let mut out = e.to_string();
    let mut src = e.source();
    while let Some(s) = src {
        let t = s.to_string();
        if !t.is_empty() && !out.contains(&t) {
            out.push_str(": ");
            out.push_str(&t);
        }
        src = s.source();
    }
    out
}

/// What to do about a failure, when the failure says: an unknown issuer is
/// a network that inspects TLS, and wants its CA.
pub fn hint(error: &str) -> Option<&'static str> {
    let e = error.to_ascii_lowercase();
    if e.contains("unknownissuer")
        || e.contains("unknown issuer")
        || e.contains("invalid peer certificate")
    {
        Some("a network that inspects TLS needs its CA: set the CA file in the network settings")
    } else if e.contains("proxy") || e.contains("tunnel") {
        Some("check the proxy in the network settings, or set it to none")
    } else {
        None
    }
}

/// One GET to `url` with `net`, no key sent: how long the answer took and
/// its status (any status is an answer), or what stopped it.
pub fn reach(net: &Net, url: &str, timeout: Duration) -> Result<(u16, u128), String> {
    let net = net.clone();
    let url = url.to_string();
    // A blocking client must be made and dropped off any Tokio runtime.
    std::thread::spawn(move || {
        let client = net
            .apply_blocking(reqwest::blocking::Client::builder())
            .connect_timeout(timeout)
            .timeout(timeout)
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(format!("ryter/{}", crate::VERSION))
            .build()
            .map_err(|e| describe(&e))?;
        let started = Instant::now();
        let resp = client.get(&url).send().map_err(|e| describe(&e))?;
        Ok((resp.status().as_u16(), started.elapsed().as_millis()))
    })
    .join()
    .unwrap_or_else(|_| Err("the request failed".into()))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use rustls::pki_types::pem::PemObject;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::atomic::AtomicUsize;

    /// A name for the test server that is not loopback's, so a proxy
    /// takes it: the client reads it as 127.0.0.1 ([`get`]), and so does
    /// [`connect_proxy`].
    const AWAY: &str = "proxied.test";

    /// A CA, and a certificate for 127.0.0.1, localhost and [`AWAY`] it
    /// signed.
    pub(crate) struct Pki {
        pub(crate) ca_pem: String,
        cert_der: Vec<u8>,
        key_der: Vec<u8>,
    }

    pub(crate) fn pki() -> Pki {
        use rcgen::{BasicConstraints, CertificateParams, IsCa, KeyPair, KeyUsagePurpose};
        let ca_key = KeyPair::generate().unwrap();
        let mut ca = CertificateParams::new(Vec::<String>::new()).unwrap();
        ca.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        ca.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
        ca.distinguished_name
            .push(rcgen::DnType::CommonName, "Ryter test CA");
        let ca_cert = ca.self_signed(&ca_key).unwrap();
        let key = KeyPair::generate().unwrap();
        let leaf = CertificateParams::new(vec![
            "localhost".to_string(),
            "127.0.0.1".to_string(),
            AWAY.to_string(),
        ])
        .unwrap();
        let cert = leaf.signed_by(&key, &ca_cert, &ca_key).unwrap();
        Pki {
            ca_pem: ca_cert.pem(),
            cert_der: cert.der().to_vec(),
            key_der: key.serialize_der(),
        }
    }

    /// An HTTPS server on 127.0.0.1 answering every request `200 hello`,
    /// on threads of its own; its port.
    pub(crate) fn https_server(pki: &Pki) -> u16 {
        use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let config = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![CertificateDer::from(pki.cert_der.clone())],
                PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(pki.key_der.clone())),
            )
            .unwrap();
        let config = Arc::new(config);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let config = config.clone();
                std::thread::spawn(move || {
                    let Ok(conn) = rustls::ServerConnection::new(config) else {
                        return;
                    };
                    let mut tls = rustls::StreamOwned::new(conn, stream);
                    let mut reader = BufReader::new(&mut tls);
                    let mut line = String::new();
                    // The request's head; a handshake refused ends here.
                    loop {
                        line.clear();
                        match reader.read_line(&mut line) {
                            Ok(0) | Err(_) => return,
                            Ok(_) if line == "\r\n" => break,
                            Ok(_) => {}
                        }
                    }
                    let _ = tls.write_all(
                        b"HTTP/1.1 200 OK\r\ncontent-length: 5\r\nconnection: close\r\n\r\nhello",
                    );
                    let _ = tls.flush();
                    tls.conn.send_close_notify();
                    let _ = tls.flush();
                });
            }
        });
        port
    }

    /// A proxy that takes CONNECT and pipes bytes both ways; its port, and
    /// how many tunnels it has opened.
    fn connect_proxy() -> (u16, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let used = Arc::new(AtomicUsize::new(0));
        let count = used.clone();
        std::thread::spawn(move || {
            for client in listener.incoming().flatten() {
                let count = count.clone();
                std::thread::spawn(move || {
                    let mut reader = BufReader::new(client.try_clone().unwrap());
                    let mut first = String::new();
                    if reader.read_line(&mut first).is_err() {
                        return;
                    }
                    let mut line = String::new();
                    loop {
                        line.clear();
                        match reader.read_line(&mut line) {
                            Ok(0) | Err(_) => return,
                            Ok(_) if line == "\r\n" => break,
                            Ok(_) => {}
                        }
                    }
                    let mut parts = first.split_whitespace();
                    let (Some("CONNECT"), Some(target)) = (parts.next(), parts.next()) else {
                        let mut c = client;
                        let _ = c.write_all(b"HTTP/1.1 405 Method Not Allowed\r\n\r\n");
                        return;
                    };
                    let target = match target.strip_prefix(AWAY) {
                        Some(port) => format!("127.0.0.1{port}"),
                        None => target.to_string(),
                    };
                    let Ok(upstream) = TcpStream::connect(target) else {
                        let mut c = client;
                        let _ = c.write_all(b"HTTP/1.1 502 Bad Gateway\r\n\r\n");
                        return;
                    };
                    count.fetch_add(1, Ordering::SeqCst);
                    let mut c = client;
                    let _ = c.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n");
                    let mut up_read = upstream.try_clone().unwrap();
                    let mut c_write = c.try_clone().unwrap();
                    let back = std::thread::spawn(move || {
                        let _ = std::io::copy(&mut up_read, &mut c_write);
                        let _ = c_write.shutdown(std::net::Shutdown::Write);
                    });
                    // Whatever the reader buffered past the head goes first.
                    let mut up_write = upstream;
                    let buffered = reader.buffer().to_vec();
                    let _ = up_write.write_all(&buffered);
                    let mut rest = reader.into_inner();
                    let _ = std::io::copy(&mut rest, &mut up_write);
                    let _ = up_write.shutdown(std::net::Shutdown::Write);
                    let _ = back.join();
                });
            }
        });
        (port, used)
    }

    fn get(net: &Net, url: &str) -> Result<String, String> {
        let client = net
            .apply_blocking(reqwest::blocking::Client::builder())
            .timeout(Duration::from_secs(10))
            .resolve(AWAY, ([127, 0, 0, 1], 0).into())
            .build()
            .map_err(|e| describe(&e))?;
        let mut body = String::new();
        client
            .get(url)
            .send()
            .map_err(|e| describe(&e))?
            .read_to_string(&mut body)
            .map_err(|e| e.to_string())?;
        Ok(body)
    }

    fn settings(
        ca_file: Option<&Path>,
        proxy: Option<&str>,
        no_proxy: Option<&str>,
    ) -> NetworkConfig {
        NetworkConfig {
            ca_file: ca_file.map(|p| p.display().to_string()),
            proxy: proxy.map(str::to_string),
            no_proxy: no_proxy.map(str::to_string),
        }
    }

    /// No system store and no environment: only what each test names.
    fn net(cfg: &NetworkConfig) -> Net {
        Net::build(cfg, &ProcessEnv::default(), None)
    }

    /// A server whose CA no bundled root knows is refused, with the reason
    /// and the hint said, and answers once the CA file is set.
    #[test]
    fn a_private_ca_is_trusted_once_its_file_is_set() {
        let pki = pki();
        let port = https_server(&pki);
        let url = format!("https://127.0.0.1:{port}/");
        let without = net(&settings(None, Some("none"), None));
        let err = get(&without, &url).unwrap_err();
        assert!(
            err.to_ascii_lowercase().contains("certificate"),
            "the cause is said: {err}"
        );
        assert!(hint(&err).unwrap().contains("CA file"), "{err}");
        let dir = tempfile::tempdir().unwrap();
        let ca = dir.path().join("corp-ca.pem");
        std::fs::write(&ca, &pki.ca_pem).unwrap();
        let with = net(&settings(Some(&ca), Some("none"), None));
        assert_eq!(get(&with, &url).unwrap(), "hello");
        let (ok, line) = with.roots_line();
        assert!(ok, "{line}");
        assert!(
            line.contains(&format!("CA file {} 1", ca.display())),
            "{line}"
        );
        // The doctor's own request says the same.
        let (status, _) = reach(&with, &url, Duration::from_secs(10)).unwrap();
        assert_eq!(status, 200);
        assert!(reach(&without, &url, Duration::from_secs(10)).is_err());
    }

    /// The proxy in settings carries the request (a CONNECT tunnel), and a
    /// host on the no_proxy list goes around it. Loopback goes around it
    /// with no list at all.
    #[test]
    fn the_proxy_is_used_and_no_proxy_goes_around_it() {
        let pki = pki();
        let port = https_server(&pki);
        let url = format!("https://{AWAY}:{port}/");
        let dir = tempfile::tempdir().unwrap();
        let ca = dir.path().join("ca.pem");
        std::fs::write(&ca, &pki.ca_pem).unwrap();
        let (proxy_port, used) = connect_proxy();
        let proxy = format!("127.0.0.1:{proxy_port}");
        let through = net(&settings(Some(&ca), Some(&proxy), None));
        assert!(through.proxied());
        assert_eq!(get(&through, &url).unwrap(), "hello");
        assert_eq!(used.load(Ordering::SeqCst), 1, "one tunnel");
        // This machine is asked directly, by any of its names.
        for local in [
            format!("https://127.0.0.1:{port}/"),
            format!("https://localhost:{port}/"),
        ] {
            assert_eq!(get(&through, &local).unwrap(), "hello", "{local}");
        }
        assert_eq!(used.load(Ordering::SeqCst), 1, "loopback went direct");
        assert!(
            through
                .proxy_line()
                .1
                .starts_with(&format!("http://{proxy} (settings)")),
            "{:?}",
            through.proxy_line()
        );
        let around = net(&settings(
            Some(&ca),
            Some(&proxy),
            Some(&format!("example.org, {AWAY}")),
        ));
        assert_eq!(get(&around, &url).unwrap(), "hello");
        assert_eq!(
            get(&around, &format!("https://127.0.0.1:{port}/")).unwrap(),
            "hello"
        );
        assert_eq!(used.load(Ordering::SeqCst), 1, "no_proxy went direct");
        assert!(
            around
                .proxy_line()
                .1
                .ends_with(&format!("not for example.org,{AWAY}"))
        );
    }

    /// With no proxy in settings, the environment's is used, and a
    /// `no_proxy` in settings replaces `NO_PROXY`; `none` turns it off.
    #[test]
    fn the_environment_proxy_follows_the_settings() {
        let pki = pki();
        let port = https_server(&pki);
        let url = format!("https://{AWAY}:{port}/");
        let dir = tempfile::tempdir().unwrap();
        let ca = dir.path().join("ca.pem");
        std::fs::write(&ca, &pki.ca_pem).unwrap();
        let (proxy_port, used) = connect_proxy();
        let env = ProcessEnv {
            https_proxy: Some(format!("http://127.0.0.1:{proxy_port}")),
            no_proxy: Some(AWAY.into()),
            ..ProcessEnv::default()
        };
        // NO_PROXY names the server: direct, as reqwest reads it.
        let only_ca = settings(Some(&ca), None, None);
        let n = Net::build(&settings(Some(&ca), None, Some("example.org")), &env, None);
        assert_eq!(get(&n, &url).unwrap(), "hello");
        assert_eq!(
            used.load(Ordering::SeqCst),
            1,
            "settings' no_proxy replaced NO_PROXY"
        );
        assert!(
            n.proxy_line().1.contains("(HTTPS_PROXY)"),
            "{:?}",
            n.proxy_line()
        );
        let off = Net::build(&settings(Some(&ca), Some("off"), None), &env, None);
        assert!(!off.proxied());
        assert_eq!(get(&off, &url).unwrap(), "hello");
        assert_eq!(used.load(Ordering::SeqCst), 1, "none goes direct");
        let said = Net::build(&only_ca, &env, None);
        assert!(said.proxy_line().1.contains(&format!("not for {AWAY}")));
        // NO_PROXY sends it direct, and loopback with it.
        assert_eq!(get(&said, &url).unwrap(), "hello");
        assert_eq!(
            get(&said, &format!("https://127.0.0.1:{port}/")).unwrap(),
            "hello"
        );
        assert_eq!(used.load(Ordering::SeqCst), 1, "NO_PROXY went direct");
        // With no list at all, the environment's proxy takes the request,
        // but never loopback.
        let bare = ProcessEnv {
            no_proxy: None,
            ..env.clone()
        };
        let n = Net::build(&only_ca, &bare, None);
        assert_eq!(get(&n, &url).unwrap(), "hello");
        assert_eq!(used.load(Ordering::SeqCst), 2, "the environment's proxy");
        assert_eq!(
            get(&n, &format!("https://localhost:{port}/")).unwrap(),
            "hello"
        );
        assert_eq!(used.load(Ordering::SeqCst), 2, "loopback went direct");
    }

    #[test]
    fn settings_are_checked_and_tidied() {
        assert_eq!(check_proxy("  "), Ok(None));
        assert_eq!(check_proxy("Direct"), Ok(Some(PROXY_OFF.into())));
        assert_eq!(
            check_proxy("proxy.corp:3128"),
            Ok(Some("http://proxy.corp:3128".into()))
        );
        assert!(
            check_proxy("socks5://p:1080")
                .unwrap_err()
                .contains("http://")
        );
        assert!(check_proxy("http://").is_err());
        assert_eq!(
            tidy_no_proxy(" localhost, .corp.example  10.0.0.0/8 "),
            Some("localhost,.corp.example,10.0.0.0/8".into())
        );
        assert_eq!(tidy_no_proxy(" , "), None);
        assert_eq!(
            shown_proxy("http://me:secret@proxy:3128"),
            "http://me:***@proxy:3128"
        );
        // No scheme (reqwest reads it as http://), a password with an `@`,
        // and no password at all.
        assert_eq!(
            shown_proxy("alice:S3cret@proxy.corp:3128"),
            "alice:***@proxy.corp:3128"
        );
        assert_eq!(shown_proxy("http://a:b@c@p:1/"), "http://a:***@p:1");
        assert_eq!(shown_proxy("http://a:pa/ss@p:1"), "http://a:***@p:1");
        assert_eq!(shown_proxy("a:pa/s@s@p:1"), "a:***@p:1");
        assert_eq!(shown_proxy("http://me@proxy:3128"), "http://me@proxy:3128");
        assert_eq!(shown_proxy("proxy:3128"), "proxy:3128");
        let saved = Some("http://alice:S3cret@proxy.corp:3128");
        assert_eq!(
            restore_password("http://alice:***@proxy.corp:8080", saved),
            "http://alice:S3cret@proxy.corp:8080"
        );
        assert_eq!(
            restore_password("http://alice:new@proxy.corp:3128", saved),
            "http://alice:new@proxy.corp:3128"
        );
        assert_eq!(restore_password("alice:***@p:1", None), "alice:***@p:1");
        // A short password goes from an error only as the address's
        // password, not from the words around it (#243's third review).
        assert_eq!(
            hide_password(
                "the test failed at http://alice:test@p:1 (send a request)",
                "http://alice:test@p:1"
            ),
            "the test failed at http://alice:***@p:1 (send a request)"
        );
        assert_eq!(
            hide_password(
                "https://example.org//a via http://alice://@p",
                "http://alice://@p"
            ),
            "https://example.org//a via http://alice:***@p"
        );
        // A setting that doesn't read never says its password either.
        let bad = check_proxy("http://alice:S3cret@proxy:99999").unwrap_err();
        assert!(
            !bad.contains("S3cret") && bad.contains("alice:***@"),
            "{bad}"
        );
        let env = ProcessEnv {
            https_proxy: Some("alice:S3cret@proxy.corp:3128".into()),
            ..ProcessEnv::default()
        };
        for cfg in [
            NetworkConfig::default(),
            NetworkConfig {
                no_proxy: Some(".corp".into()),
                ..NetworkConfig::default()
            },
            NetworkConfig {
                proxy: Some("http://alice:S3cret@proxy:99999".into()),
                ..NetworkConfig::default()
            },
        ] {
            let (_, line) = Net::build(&cfg, &env, None).proxy_line();
            assert!(!line.contains("S3cret"), "{line}");
        }
        let dir = tempfile::tempdir().unwrap();
        let junk = dir.path().join("junk.pem");
        std::fs::write(&junk, "not a certificate").unwrap();
        assert!(read_ca_file(&junk).unwrap_err().contains("no certificate"));
        assert!(read_ca_file(&dir.path().join("missing.pem")).is_err());
        // A file that doesn't read is said, and the rest still works.
        let n = net(&settings(Some(&junk), Some("ftp://x"), None));
        assert!(!n.roots_line().0);
        assert!(!n.proxy_line().0);
        assert!(n.proxy_line().1.contains("left out"));
        // The bundled roots are always there.
        assert!(bundled_count() > 100);
        // A DER file is read as one certificate.
        let der = dir.path().join("ca.der");
        let p = pki();
        let ca = rustls::pki_types::CertificateDer::from_pem_slice(p.ca_pem.as_bytes()).unwrap();
        std::fs::write(&der, ca.as_ref()).unwrap();
        assert_eq!(read_ca_file(&der).unwrap().count(), 1);
    }
}
