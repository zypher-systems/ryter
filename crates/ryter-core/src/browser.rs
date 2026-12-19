//! `view_page` (0.71.0): a screenshot of the running product's page, taken
//! with a headless Chromium the user already has, for the plan mode.
//!
//! Ryter ships no browser. It looks for one on `PATH` (or takes the path
//! set in `/settings`), and the user approves it once per project, the way
//! they approve the run file: the yes is kept in Ryter's own folder
//! (`~/.ryter/browser-approved.toml`), outside the project, and names the
//! browser it was for (its path, size and modification time), so another
//! binary, or a new one at the same path, asks again.
//!
//! The page is the product's own: the address must be at the run file's
//! `ready` address (its scheme, host and port), on this machine. Every
//! other address is refused here, and the browser is held to that address
//! while it runs: every other host, a redirect's or a script's, a
//! subresource's or a navigation's, goes to a proxy that doesn't exist
//! ([`browser_args`]). The web tools' rules for the rest of the web are not
//! changed by this.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

use crate::error::{Error, Result};

/// The names a Chromium goes by on `PATH`, in the order they are tried.
pub const NAMES: &[&str] = &[
    "chromium",
    "chromium-browser",
    "google-chrome",
    "google-chrome-stable",
];

/// The window size a page is shot at when the call names none.
pub const DEFAULT_SIZE: (u32, u32) = (1280, 800);

/// The smallest and largest window a call may ask for, on each side.
pub const MIN_SIDE: u32 = 200;
/// See [`MIN_SIDE`].
pub const MAX_SIDE: u32 = 2560;

/// How long the browser has to load the page and write the screenshot.
pub const TIMEOUT: Duration = Duration::from_secs(30);

/// The verb both screens put on a `view_page` row.
pub const VERB: &str = "viewed";

/// The note the approval card carries, in both screens.
pub const CARD_NOTE: &str =
    "runs this browser headless on the product's own address · asked once for this project";

/// Where the TUI sets the browser's path, for the words both screens share.
pub const TUI_SETTING: &str = "/settings → browser";
/// Where the window sets it.
pub const WINDOW_SETTING: &str = "Settings → Session → Browser";

/// What the model is told when no browser is found: which to install, and
/// where a path is set instead.
pub fn no_browser() -> String {
    format!(
        "view_page needs Chromium or Google Chrome, and none was found on PATH ({}). Ryter \
         ships no browser. Tell the user to install Chromium (their package manager's \
         `chromium`), or to set its path in {TUI_SETTING} (the window: {WINDOW_SETTING}).",
        NAMES.join(", ")
    )
}

/// The browser to run: the configured one when there is one, otherwise the
/// first of [`NAMES`] in the folders `path` lists (the process's `PATH`).
/// `Err` is what the model is told.
///
/// The path is kept as found, never resolved through its links: a snap's
/// `/snap/bin/chromium` is a link to `/usr/bin/snap`, which picks the app
/// to start by the name it was run as, so the link's own path is the one
/// to run (and the one the user approves).
pub fn find(
    configured: Option<&str>,
    path: Option<&std::ffi::OsStr>,
) -> std::result::Result<PathBuf, String> {
    if let Some(c) = configured.map(str::trim).filter(|c| !c.is_empty()) {
        let p = crate::net::expand_home(c);
        return if runnable(&p) {
            Ok(as_found(p))
        } else {
            Err(format!(
                "the browser set in {TUI_SETTING} ({c}) is not a program that can be run. Tell \
                 the user to fix its path, or to empty it so Ryter looks on PATH."
            ))
        };
    }
    let dirs: Vec<PathBuf> = path
        .map(|p| std::env::split_paths(p).collect())
        .unwrap_or_default();
    for name in NAMES {
        for dir in &dirs {
            let p = dir.join(name);
            if runnable(&p) {
                return Ok(as_found(p));
            }
        }
    }
    Err(no_browser())
}

/// The folders a browser is looked for in: the process's `PATH`. A test
/// sets its own ([`TEST_PATH`]), so what is installed on the machine never
/// decides it.
pub(crate) fn search_path() -> Option<std::ffi::OsString> {
    #[cfg(test)]
    if let Some(p) = TEST_PATH.with(|p| p.borrow().clone()) {
        return Some(p);
    }
    std::env::var_os("PATH")
}

#[cfg(test)]
thread_local! {
    /// This thread's `PATH` for [`search_path`], in tests.
    pub(crate) static TEST_PATH: std::cell::RefCell<Option<std::ffi::OsString>> =
        const { std::cell::RefCell::new(None) };
}

/// `p` made absolute (a relative `PATH` entry, say) without following its
/// links; see [`find`].
fn as_found(p: PathBuf) -> PathBuf {
    std::path::absolute(&p).unwrap_or(p)
}

fn runnable(p: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(p) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// `scheme://host:port` of a plain http(s) address, the port filled in;
/// `None` for anything else (credentials, a space, another scheme).
fn origin(url: &str) -> Option<(String, String, u16)> {
    if url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    let (scheme, rest) = url.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    let default = match scheme.as_str() {
        "http" => 80,
        "https" => 443,
        _ => return None,
    };
    let authority = rest.split(['/', '?', '#']).next()?;
    if authority.is_empty() || authority.contains(['@', '\\']) {
        return None;
    }
    let (host, port) = if let Some(v6) = authority.strip_prefix('[') {
        let (host, after) = v6.split_once(']')?;
        (format!("[{host}]"), after)
    } else {
        match authority.split_once(':') {
            Some((h, p)) => (h.to_string(), p),
            None => (authority.to_string(), ""),
        }
    };
    let port = match port.strip_prefix(':').unwrap_or(port) {
        "" => default,
        p => p.parse().ok()?,
    };
    Some((scheme, host.to_ascii_lowercase(), port))
}

/// The page to shoot: `asked` (a path such as `/settings`, or a whole
/// address) at the run file's `ready` address, or `ready` itself when the
/// call names none. Anything that is not at `ready`'s scheme, host and
/// port, or not on this machine, is refused with what the model is told.
pub fn target(ready: &str, asked: Option<&str>) -> std::result::Result<String, String> {
    let Some((scheme, host, port)) = origin(ready).filter(|_| crate::tools::on_this_machine(ready))
    else {
        return Err(format!(
            "the run file's `ready` address ({ready}) is not an http address on this machine, so \
             view_page has no page of the product's to look at"
        ));
    };
    let base = format!("{scheme}://{host}:{port}");
    let asked = asked.map(str::trim).filter(|a| !a.is_empty());
    let url = match asked {
        None => return Ok(ready.to_string()),
        Some(p) if p.starts_with('/') && !p.starts_with("//") => format!("{base}{p}"),
        Some(u) => u.to_string(),
    };
    let ok = origin(&url).is_some_and(|o| o == (scheme.clone(), host.clone(), port))
        && crate::tools::on_this_machine(&url);
    if ok {
        Ok(url)
    } else {
        Err(format!(
            "view_page looks only at the product's own address, {base} (the run file's `ready`), \
             and {} isn't there. Give a path such as /settings, or an address at {base}.",
            asked.unwrap_or_default()
        ))
    }
}

/// The window size a call asks for, kept between [`MIN_SIDE`] and
/// [`MAX_SIDE`]; [`DEFAULT_SIZE`] for what it doesn't name.
pub fn size(args: &Value) -> (u32, u32) {
    let side = |key: &str, default: u32| {
        args.get(key).and_then(Value::as_u64).map_or(default, |v| {
            v.clamp(u64::from(MIN_SIDE), u64::from(MAX_SIDE)) as u32
        })
    };
    (
        side("width", DEFAULT_SIZE.0),
        side("height", DEFAULT_SIZE.1),
    )
}

/// What a `view_page` row says after its verb, in both screens:
/// `page http://127.0.0.1:8000/ 1280×800`. With no address in the call,
/// `the product's address` stands for it.
pub fn row_words(args: &Value) -> String {
    let (w, h) = size(args);
    let url = args
        .get("url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .unwrap_or("the product's address");
    let url: String = url.chars().take(80).collect();
    format!("page {url} {w}×{h}")
}

// ---------------------------------------------------------------------------
// The user's yes, kept per project
// ---------------------------------------------------------------------------

fn approvals_path(home: &Path) -> PathBuf {
    home.join("browser-approved.toml")
}

/// One project's yes: the browser's path, and its size and modification
/// time when the yes was given, so a binary replaced at the same path asks
/// again. An entry from before 0.74.0 is the path alone: it reads, and it
/// asks again once.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
enum Approval {
    Stamped {
        path: String,
        size: u64,
        /// Nanoseconds since the Unix epoch.
        mtime: i64,
    },
    PathOnly(String),
}

/// The browser as it stands on disk (through a link, its target): its
/// size and modification time. `None` when it can't be read.
fn stamp(browser: &Path) -> Option<(u64, i64)> {
    let meta = std::fs::metadata(browser).ok()?;
    let mtime = meta
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_nanos();
    Some((meta.len(), i64::try_from(mtime).ok()?))
}

fn approvals_here(path: &Path) -> Result<BTreeMap<String, Approval>> {
    let bad = |e: String| Error::Io(format!("{}: {e}", path.display()));
    match std::fs::read_to_string(path) {
        Ok(t) => toml::from_str(&t).map_err(|e| bad(e.message().to_string())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(e) => Err(bad(e.to_string())),
    }
}

/// Whether the user approved running `browser` for the project at `root`,
/// as it stands now: the same path, and the same size and modification
/// time as when they said yes.
pub fn approved(home: &Path, root: &Path, browser: &Path) -> bool {
    let path = approvals_path(home);
    let key = crate::run::key(root);
    let browser = browser.to_path_buf();
    crate::outside::run(move || {
        let Some(now) = stamp(&browser) else {
            return false;
        };
        let shown = browser.display().to_string();
        approvals_here(&path)
            .ok()
            .and_then(|all| all.get(&key).cloned())
            .is_some_and(|a| match a {
                Approval::Stamped { path, size, mtime } => path == shown && (size, mtime) == now,
                Approval::PathOnly(_) => false,
            })
    })
}

/// Record that the user approved `browser` for the project at `root`, as
/// it stands now.
pub fn approve(home: &Path, root: &Path, browser: &Path) -> Result<()> {
    let path = approvals_path(home);
    let key = crate::run::key(root);
    let browser = browser.to_path_buf();
    let home = home.to_path_buf();
    crate::outside::run(move || {
        let (size, mtime) = stamp(&browser)
            .ok_or_else(|| Error::Io(format!("{}: can't be read", browser.display())))?;
        let mut all = approvals_here(&path)?;
        all.insert(
            key,
            Approval::Stamped {
                path: browser.display().to_string(),
                size,
                mtime,
            },
        );
        let out = toml::to_string(&all).map_err(|e| Error::Io(e.to_string()))?;
        std::fs::create_dir_all(&home).map_err(|e| Error::Io(e.to_string()))?;
        std::fs::write(&path, out).map_err(|e| Error::Io(format!("{}: {e}", path.display())))
    })
}

// ---------------------------------------------------------------------------
// The screenshot
// ---------------------------------------------------------------------------

/// A folder of its own under the system's temporary folder, `0700`,
/// removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> std::io::Result<Self> {
        let dir = std::env::temp_dir().join(format!("ryter-view-{}", uuid::Uuid::now_v7()));
        let mut b = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            b.mode(0o700);
        }
        b.create(&dir)?;
        Ok(Self(dir))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The proxy every address but the product's is sent to. `.invalid` never
/// resolves (RFC 6761), so a request sent there fails at once, and
/// Chromium does not fall back to a direct connection for a proxy set on
/// its command line.
pub const NO_PROXY: &str = "http://ryter-view-page.invalid:9";

/// The arguments the browser is run with: headless, a fresh profile of its
/// own, the screenshot to `shot`, and the page last. Its sandbox is left as
/// Chromium sets it.
///
/// The browser reaches only the page's own `host:port`: everything else
/// goes to [`NO_PROXY`] and fails, whether a redirect, a meta refresh, a
/// script's navigation or a subresource asks for it. `<-loopback>` takes
/// away Chromium's own exception for this machine's addresses, so another
/// port here is held back too, and WebRTC is kept off UDP that the proxy
/// can't see.
pub fn browser_args(profile: &Path, shot: &Path, (w, h): (u32, u32), url: &str) -> Vec<String> {
    let mut args: Vec<String> = vec![
        "--headless=new".into(),
        "--disable-gpu".into(),
        "--no-first-run".into(),
        "--no-default-browser-check".into(),
        format!("--user-data-dir={}", profile.display()),
        format!("--screenshot={}", shot.display()),
        format!("--window-size={w},{h}"),
        format!("--proxy-server={NO_PROXY}"),
    ];
    // `<-loopback>` first: Chromium applies the list in order, and with it
    // last it took the product's own address back off the bypass, so the
    // page itself went to the dead proxy (found with Chromium 158 headless).
    let own = origin(url).map_or_else(String::new, |(_, host, port)| format!(";{host}:{port}"));
    args.push(format!("--proxy-bypass-list=<-loopback>{own}"));
    args.push("--force-webrtc-ip-handling-policy=disable_non_proxied_udp".into());
    // Never the user's keyring: Chromium otherwise asks KWallet or the
    // Secret Service for its password store at start, which on a fresh or
    // locked session waits forever (and on a locked one would ask the user
    // to unlock it, for a screenshot).
    args.push("--password-store=basic".into());
    args.push(url.into());
    args
}

/// Shoot `url` at `size` with `browser`, in `cwd`, within `timeout`. The
/// screenshot comes back as an image part; `Err` is what the model is told.
/// `Esc` ends the browser and everything it started.
pub fn screenshot(
    browser: &Path,
    url: &str,
    size: (u32, u32),
    cwd: &Path,
    timeout: Duration,
    cancel: &crate::cancel::Cancel,
) -> Result<std::result::Result<crate::media::Part, String>> {
    let scratch = Scratch::new().map_err(|e| Error::Io(format!("view_page: {e}")))?;
    let profile = scratch.0.join("profile");
    let shot = scratch.0.join("page.png");
    let log = scratch.0.join("browser.log");
    let out = std::fs::File::create(&log).map_err(|e| Error::Io(e.to_string()))?;
    let err = out.try_clone().map_err(|e| Error::Io(e.to_string()))?;
    // Set up as every command Ryter runs is (its keys kept out, a process
    // group of its own), and the browser run as itself: `exec "$0" "$@"`
    // passes each argument as it is, with no shell reading it.
    let mut command = crate::tools::shell::command(r#"exec "$0" "$@""#, cwd);
    command
        .arg(browser)
        .args(browser_args(&profile, &shot, size, url))
        .stdout(out)
        .stderr(err);
    let mut child = command.spawn().map_err(|e| {
        Error::Io(format!(
            "view_page: {} can't be run: {e}",
            browser.display()
        ))
    })?;
    let pgid = child.id();
    cancel.register_pgid(pgid);
    let started = std::time::Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) => {}
            Err(_) => break None,
        }
        if cancel.is_cancelled() {
            crate::tools::shell::end_child(&mut child);
            cancel.unregister_pgid(pgid);
            return Err(Error::Cancelled);
        }
        if started.elapsed() > timeout {
            crate::tools::shell::end_child(&mut child);
            cancel.unregister_pgid(pgid);
            return Ok(Err(format!(
                "view_page: the browser took longer than {}s on {url} and was stopped. Is the \
                 product up? run_project (action `status`) says, from the build mode.",
                timeout.as_secs()
            )));
        }
        std::thread::sleep(Duration::from_millis(25));
    };
    // What it left running (a helper process) goes with it.
    crate::tools::shell::end_group(pgid);
    cancel.unregister_pgid(pgid);
    let said = std::fs::read_to_string(&log).unwrap_or_default();
    match std::fs::read(&shot) {
        Ok(bytes) if !bytes.is_empty() => {
            let (w, h) = size;
            Ok(crate::media::from_bytes(
                &format!("page {w}×{h}.png"),
                &bytes,
            ))
        }
        _ => Ok(Err(format!(
            "view_page: the browser wrote no screenshot of {url}{}.{}",
            status
                .and_then(|s| s.code())
                .map(|c| format!(" (exit {c})"))
                .unwrap_or_default(),
            match crate::run::last_lines(&said, 6) {
                l if l.trim().is_empty() => String::new(),
                l => format!(" It said:\n{l}"),
            }
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A stand-in for Chromium: writes the sample PNG where `--screenshot=`
    /// says, and records its arguments beside itself.
    pub(crate) fn fake_browser(dir: &Path) -> PathBuf {
        let png = dir.join("sample.png");
        std::fs::write(&png, crate::media::SAMPLE_PNG).unwrap();
        let script = dir.join("chromium");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{args}'\nfor a in \"$@\"; do\n  case \"$a\" in\n    --screenshot=*) cp '{png}' \"${{a#--screenshot=}}\" ;;\n  esac\ndone\n",
                args = dir.join("args.txt").display(),
                png = png.display()
            ),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        script
    }

    #[test]
    fn a_browser_is_found_on_path_or_where_set_and_none_says_what_to_install() {
        let dir = tempfile::tempdir().unwrap();
        let fake = fake_browser(dir.path());
        let empty = tempfile::tempdir().unwrap();
        // On PATH, by one of its names.
        let path = std::env::join_paths([empty.path(), dir.path()]).unwrap();
        assert_eq!(find(None, Some(&path)).unwrap(), fake);
        // Where the user set it, PATH or not.
        assert_eq!(find(Some(&fake.display().to_string()), None).unwrap(), fake);
        // Set to something that isn't there: said, not looked past.
        let wrong = find(Some("/no/such/chromium"), Some(&path)).unwrap_err();
        assert!(wrong.contains("/settings → browser"), "{wrong}");
        // None: which to install.
        let none = find(None, Some(empty.path().as_os_str())).unwrap_err();
        assert_eq!(none, no_browser());
        assert!(none.contains("install Chromium"), "{none}");
        assert!(none.contains("Ryter ships no browser"), "{none}");
        // A file that can't be run is not a browser.
        #[cfg(unix)]
        {
            std::fs::write(empty.path().join("chromium"), "x").unwrap();
            assert!(find(None, Some(empty.path().as_os_str())).is_err());
        }
    }

    #[test]
    fn only_the_products_own_address_is_shot() {
        let ready = "http://localhost:8000/healthz";
        assert_eq!(target(ready, None).unwrap(), ready);
        assert_eq!(
            target(ready, Some("/settings?tab=2")).unwrap(),
            "http://localhost:8000/settings?tab=2"
        );
        assert_eq!(
            target(ready, Some("http://LOCALHOST:8000/a")).unwrap(),
            "http://LOCALHOST:8000/a"
        );
        for refused in [
            "https://example.com/",
            "http://127.0.0.1:8000/",
            "http://localhost:8001/",
            "https://localhost:8000/",
            "http://user@localhost:8000/",
            "//example.com/x",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "http://localhost:8000/a b",
            "--remote-debugging-port=9222",
            "localhost:8000/",
            "http://169.254.169.254/latest/meta-data",
        ] {
            assert!(target(ready, Some(refused)).is_err(), "{refused}");
        }
        // A ready address off this machine gives nothing to shoot.
        assert!(target("http://10.0.0.5:8000/", None).is_err());
        assert!(target("https://example.com/", Some("/")).is_err());
        // The default port is the scheme's.
        assert_eq!(
            target("http://127.0.0.1/", Some("http://127.0.0.1:80/x")).unwrap(),
            "http://127.0.0.1:80/x"
        );
    }

    #[test]
    fn the_size_is_kept_in_bounds_and_the_row_says_it() {
        assert_eq!(size(&json!({})), DEFAULT_SIZE);
        assert_eq!(
            size(&json!({"width": 10, "height": 99999})),
            (MIN_SIDE, MAX_SIDE)
        );
        assert_eq!(
            row_words(&json!({"url": "http://127.0.0.1:3000/", "width": 800, "height": 600})),
            "page http://127.0.0.1:3000/ 800×600"
        );
        assert_eq!(row_words(&json!({})), "page the product's address 1280×800");
    }

    #[test]
    fn an_approval_is_the_projects_and_the_browsers() {
        let home = tempfile::tempdir().unwrap();
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let chromium = bin.path().join("chromium");
        let chrome = bin.path().join("chrome");
        std::fs::write(&chromium, "one").unwrap();
        std::fs::write(&chrome, "two").unwrap();
        assert!(!approved(home.path(), a.path(), &chromium));
        approve(home.path(), a.path(), &chromium).unwrap();
        assert!(approved(home.path(), a.path(), &chromium));
        // Another project, or another browser, asks again.
        assert!(!approved(home.path(), b.path(), &chromium));
        assert!(!approved(home.path(), a.path(), &chrome));
        // Kept outside the project.
        assert!(home.path().join("browser-approved.toml").exists());
        assert!(!a.path().join(".ryter").exists());
        // A browser that is gone is not approved, and can't be.
        let gone = bin.path().join("gone");
        assert!(!approved(home.path(), a.path(), &gone));
        assert!(approve(home.path(), a.path(), &gone).is_err());
    }

    /// A new binary put at the approved path asks again: the yes was for
    /// the one the user saw.
    #[test]
    fn a_changed_browser_at_the_same_path_asks_again() {
        let home = tempfile::tempdir().unwrap();
        let a = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let chromium = bin.path().join("chromium");
        std::fs::write(&chromium, "the one approved").unwrap();
        approve(home.path(), a.path(), &chromium).unwrap();
        assert!(approved(home.path(), a.path(), &chromium));
        std::fs::write(&chromium, "another binary, longer than the first").unwrap();
        assert!(!approved(home.path(), a.path(), &chromium));
        // Same size, another time: asks again too.
        approve(home.path(), a.path(), &chromium).unwrap();
        let f = std::fs::File::options()
            .write(true)
            .open(&chromium)
            .unwrap();
        f.set_modified(std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_000))
            .unwrap();
        drop(f);
        assert!(!approved(home.path(), a.path(), &chromium));
    }

    /// A yes kept before the size and time were (the path alone) still
    /// reads, and asks again once; the new yes is kept with them.
    #[test]
    fn an_old_path_only_approval_asks_again_once() {
        let home = tempfile::tempdir().unwrap();
        let a = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let chromium = bin.path().join("chromium");
        std::fs::write(&chromium, "x").unwrap();
        let other = tempfile::tempdir().unwrap();
        let old = format!(
            "{:?} = {:?}\n{:?} = {:?}\n",
            crate::run::key(a.path()),
            chromium.display().to_string(),
            crate::run::key(other.path()),
            "/usr/bin/chromium",
        );
        std::fs::write(home.path().join("browser-approved.toml"), old).unwrap();
        assert!(!approved(home.path(), a.path(), &chromium));
        approve(home.path(), a.path(), &chromium).unwrap();
        assert!(approved(home.path(), a.path(), &chromium));
        // The other project's old line is kept as it was.
        let kept = std::fs::read_to_string(home.path().join("browser-approved.toml")).unwrap();
        assert!(kept.contains("/usr/bin/chromium"), "{kept}");
    }

    #[cfg(unix)]
    #[test]
    fn the_browser_runs_headless_and_the_screenshot_is_an_image() {
        let dir = tempfile::tempdir().unwrap();
        let fake = fake_browser(dir.path());
        let cancel = crate::cancel::Cancel::new();
        let part = screenshot(
            &fake,
            "http://127.0.0.1:9/",
            (800, 600),
            dir.path(),
            TIMEOUT,
            &cancel,
        )
        .unwrap()
        .unwrap();
        assert!(part.is_image());
        assert_eq!(part.media().name, "page 800×600.png");
        let args = std::fs::read_to_string(dir.path().join("args.txt")).unwrap();
        let args: Vec<&str> = args.lines().collect();
        assert_eq!(
            args[..4],
            [
                "--headless=new",
                "--disable-gpu",
                "--no-first-run",
                "--no-default-browser-check"
            ]
        );
        assert!(args[4].starts_with("--user-data-dir="));
        assert!(args[5].starts_with("--screenshot="));
        assert_eq!(args[6], "--window-size=800,600");
        // Held to the page's own host and port.
        assert_eq!(args[7], format!("--proxy-server={NO_PROXY}"));
        assert_eq!(args[8], "--proxy-bypass-list=<-loopback>;127.0.0.1:9");
        assert_eq!(
            args[9],
            "--force-webrtc-ip-handling-policy=disable_non_proxied_udp"
        );
        assert_eq!(args[10], "--password-store=basic");
        assert_eq!(args[11], "http://127.0.0.1:9/");
        assert_eq!(args.len(), 12);
        // No sandbox flag: Chromium's own is left as it is.
        assert!(!args.iter().any(|a| a.contains("sandbox")));
        // The fresh profile and the shot are gone with the call.
        let profile = args[4].trim_start_matches("--user-data-dir=");
        assert!(!Path::new(profile).parent().unwrap().exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_browser_that_writes_nothing_or_hangs_is_said() {
        let dir = tempfile::tempdir().unwrap();
        let cancel = crate::cancel::Cancel::new();
        let quiet = dir.path().join("quiet");
        std::fs::write(
            &quiet,
            "#!/bin/sh\necho 'net::ERR_CONNECTION_REFUSED' >&2\nexit 3\n",
        )
        .unwrap();
        let hangs = dir.path().join("hangs");
        std::fs::write(&hangs, "#!/bin/sh\nsleep 30\n").unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            for p in [&quiet, &hangs] {
                std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
        let why = screenshot(
            &quiet,
            "http://127.0.0.1:9/",
            DEFAULT_SIZE,
            dir.path(),
            TIMEOUT,
            &cancel,
        )
        .unwrap()
        .unwrap_err();
        assert!(why.contains("wrote no screenshot"), "{why}");
        assert!(why.contains("exit 3"), "{why}");
        assert!(why.contains("ERR_CONNECTION_REFUSED"), "{why}");
        let t0 = std::time::Instant::now();
        let why = screenshot(
            &hangs,
            "http://127.0.0.1:9/",
            DEFAULT_SIZE,
            dir.path(),
            Duration::from_millis(300),
            &cancel,
        )
        .unwrap()
        .unwrap_err();
        assert!(why.contains("took longer"), "{why}");
        assert!(t0.elapsed() < Duration::from_secs(10));
    }

    /// A link is run by its own path, not the file it points to: a snap's
    /// `/snap/bin/chromium` → `/usr/bin/snap` picks the app by that name.
    #[cfg(unix)]
    #[test]
    fn a_linked_browser_is_run_and_approved_by_the_links_path() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("snap");
        // A multicall program: what it does depends on the name it was run as.
        std::fs::write(
            &real,
            format!(
                "#!/bin/sh\ncase \"$(basename \"$0\")\" in\n  chromium) for a in \"$@\"; do case \"$a\" in --screenshot=*) cp '{png}' \"${{a#--screenshot=}}\" ;; esac; done ;;\n  *) echo \"unknown flag $1\" >&2; exit 1 ;;\nesac\n",
                png = {
                    let png = dir.path().join("sample.png");
                    std::fs::write(&png, crate::media::SAMPLE_PNG).unwrap();
                    png.display().to_string()
                }
            ),
        )
        .unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let bin = dir.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let link = bin.join("chromium");
        std::os::unix::fs::symlink(&real, &link).unwrap();

        let found = find(None, Some(bin.as_os_str())).unwrap();
        assert_eq!(found, link);
        assert_eq!(find(Some(&link.display().to_string()), None).unwrap(), link);
        let cancel = crate::cancel::Cancel::new();
        let part = screenshot(
            &found,
            "http://127.0.0.1:9/",
            (800, 600),
            dir.path(),
            TIMEOUT,
            &cancel,
        )
        .unwrap()
        .unwrap();
        assert!(part.is_image());
        // The yes names the link, and the target is another browser.
        let home = tempfile::tempdir().unwrap();
        approve(home.path(), dir.path(), &found).unwrap();
        assert!(approved(home.path(), dir.path(), &link));
        assert!(!approved(home.path(), dir.path(), &real));
    }

    #[test]
    fn the_browser_is_held_to_the_pages_own_host_and_port() {
        let args =
            |url: &str| browser_args(Path::new("/p"), Path::new("/s.png"), DEFAULT_SIZE, url);
        for (url, bypass) in [
            (
                "http://localhost:8000/settings",
                "<-loopback>;localhost:8000",
            ),
            ("http://127.0.0.1/", "<-loopback>;127.0.0.1:80"),
            ("https://[::1]:8443/a?b", "<-loopback>;[::1]:8443"),
        ] {
            let a = args(url);
            assert!(a.contains(&format!("--proxy-server={NO_PROXY}")), "{a:?}");
            assert!(
                a.contains(&format!("--proxy-bypass-list={bypass}")),
                "{a:?}"
            );
            assert_eq!(a.last().unwrap(), url);
        }
        // The proxy can't be reached: `.invalid` never resolves.
        assert!(origin(NO_PROXY).unwrap().1.ends_with(".invalid"));
        // Nothing is let past for an address with no origin.
        assert!(args("not a url").contains(&"--proxy-bypass-list=<-loopback>".to_string()));
    }
}
