//! Updating Ryter itself from its releases on codevault (`ryter update`, and
//! the check at launch).
//!
//! A release carries `SHA256SUMS` and `SHA256SUMS.sig`, an ed25519 signature
//! over the sums made by the release workflow with a key only it holds.
//! Ryter installs a release only when that signature matches the public key
//! built into it and the download matches its sum. A checksum from the same
//! release alone would only catch a corrupt download, not a release someone
//! tampered with. The new binary must then run and report its version
//! before it replaces this one, the way `install.sh` replaces it, so a
//! running Ryter keeps working until it restarts.

use std::ffi::OsStr;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use base64::Engine;
use ed25519_dalek::{Signature, VerifyingKey};
use sha2::{Digest, Sha256};

use crate::config::{UpdateMode, WindowChoice};
use crate::error::{Error, Result};

/// The latest published release. Drafts are never listed, so publishing a
/// release is what offers it to everyone.
const LATEST: &str = "https://codevault.sh/api/repos/zypher-systems~Ryter/releases/latest";
/// Release files: `<DOWNLOADS>/<tag>/<file>`.
const DOWNLOADS: &str = "https://codevault.sh/zypher-systems/Ryter/releases/download";
/// A release's page, with its notes: `<PAGES>/<tag>`.
const PAGES: &str = "https://codevault.sh/zypher-systems/Ryter/releases/tag";
/// Where the source is, for `cargo install --git`.
const SOURCE: &str = "https://codevault.sh/zypher-systems/Ryter";

/// The public half of the release signing key, as the release workflow
/// checks every signature against it.
const RELEASE_KEY_PEM: &str = include_str!("../../../release/ryter-release.pub.pem");

/// The key a release must be signed with, base64 (32 bytes, ed25519): the
/// release key, or `RYTER_UPDATE_PUBKEY` at build time (a fork, a test).
fn built_in_key() -> String {
    match option_env!("RYTER_UPDATE_PUBKEY") {
        Some(key) => key.to_string(),
        None => key_from_pem(RELEASE_KEY_PEM).unwrap_or_default(),
    }
}

/// The raw key in an ed25519 `PUBLIC KEY` PEM (what `openssl pkey -pubout`
/// writes), base64.
fn key_from_pem(pem: &str) -> Option<String> {
    // SubjectPublicKeyInfo for ed25519: this prefix, then the 32-byte key.
    const PREFIX: [u8; 12] = [
        0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
    ];
    let body: String = pem
        .lines()
        .skip_while(|l| !l.starts_with("-----BEGIN PUBLIC KEY-----"))
        .skip(1)
        .take_while(|l| !l.starts_with("-----END"))
        .collect();
    let der = base64::engine::general_purpose::STANDARD
        .decode(body.trim())
        .ok()?;
    let key = der.strip_prefix(&PREFIX[..])?;
    (key.len() == 32).then(|| base64::engine::general_purpose::STANDARD.encode(key))
}

/// Set by the release workflow on the binaries it publishes. Only those
/// replace themselves; a cargo build (installed or in a checkout, wherever
/// its target folder is) updates the way it was built.
const RELEASE_BUILD: bool = option_env!("RYTER_RELEASE_BUILD").is_some();

/// Whether this binary came from a release, and so may replace itself.
pub fn is_release_build() -> bool {
    RELEASE_BUILD
}

/// What to say when a newer release is out and this build can't take it:
/// one built with cargo updates the way it was built.
pub fn built_with_cargo(avail: &Available, current: Version) -> String {
    format!(
        "Ryter {} is out (you have {current}). This Ryter was built with cargo, so update it \
         the way you built it, or install the release: {INSTALL}. What's new: {}",
        avail.version, avail.notes
    )
}

/// The launch check runs at most this often.
const CHECK_EVERY_SECS: u64 = 24 * 60 * 60;

/// The install script, for when Ryter can't replace itself.
const INSTALL: &str =
    "curl -fsSL https://codevault.sh/zypher-systems/Ryter/raw/main/install.sh | sh";

/// The install script, putting Ryter in `dir`.
fn install_into(dir: &Path) -> String {
    format!(
        "curl -fsSL https://codevault.sh/zypher-systems/Ryter/raw/main/install.sh | \
         RYTER_INSTALL_DIR={} sh",
        sh_quoted(dir)
    )
}

/// `path` as one shell word, to paste: in single quotes, each `'` in it
/// closed, escaped and reopened (`'\''`).
fn sh_quoted(path: &Path) -> String {
    format!("'{}'", path.display().to_string().replace('\'', r"'\''"))
}

/// `MAJOR.MINOR.PATCH`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(pub u64, pub u64, pub u64);

impl Version {
    /// `v0.9.1` or `0.9.1`. Anything else (a pre-release tag) is `None`.
    pub fn parse(s: &str) -> Option<Self> {
        let mut parts = s.trim().trim_start_matches('v').split('.');
        let v = Version(
            parts.next()?.parse().ok()?,
            parts.next()?.parse().ok()?,
            parts.next()?.parse().ok()?,
        );
        parts.next().is_none().then_some(v)
    }

    /// This build's version.
    pub fn current() -> Self {
        Self::parse(env!("CARGO_PKG_VERSION")).expect("the crate's version is MAJOR.MINOR.PATCH")
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

/// Where releases come from, and the key they must be signed with.
#[derive(Debug, Clone)]
pub struct Source {
    /// The latest release, as codevault's API describes it (or GitHub's, for
    /// a mirror in its shape).
    pub latest: String,
    /// Release files: `<downloads>/<tag>/<file>`.
    pub downloads: String,
    /// The signing key, base64.
    pub key: String,
}

impl Source {
    /// codevault, or a mirror at `RYTER_UPDATE_URL` (`<url>/latest`, and
    /// files at `<url>/download/<tag>/<file>`). Either way a release must be
    /// signed with the key built into this binary.
    pub fn new() -> Self {
        match std::env::var("RYTER_UPDATE_URL") {
            Ok(url) if !url.trim().is_empty() => {
                let url = url.trim().trim_end_matches('/');
                Self {
                    latest: format!("{url}/latest"),
                    downloads: format!("{url}/download"),
                    key: built_in_key(),
                }
            }
            _ => Self {
                latest: LATEST.into(),
                downloads: DOWNLOADS.into(),
                key: built_in_key(),
            },
        }
    }
}

impl Default for Source {
    fn default() -> Self {
        Self::new()
    }
}

/// A release newer than this build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Available {
    /// Its version.
    pub version: Version,
    /// Its tag (`v0.9.1`).
    pub tag: String,
    /// Its page, with the release notes.
    pub notes: String,
}

/// The latest release, if it is newer than `current`.
pub fn check(src: &Source, current: Version) -> Result<Option<Available>> {
    Ok(latest(src)?.filter(|avail| avail.version > current))
}

/// The latest published release, whatever its version. `None`: a draft or
/// prerelease, or a tag that isn't a version.
fn latest(src: &Source) -> Result<Option<Available>> {
    let client = client(Duration::from_secs(15))?;
    let body = get(&client, &src.latest, 1 << 20).map_err(|e| {
        let why = match e {
            Error::Io(m) => m,
            e => e.to_string(),
        };
        Error::Io(format!("couldn't check for a newer release: {why}"))
    })?;
    let release: serde_json::Value = serde_json::from_slice(&body)
        .map_err(|e| Error::Io(format!("the release list didn't parse: {e}")))?;
    if release["draft"] == true || release["prerelease"] == true {
        return Ok(None);
    }
    // codevault names the tag `tag`; GitHub's shape, `tag_name`.
    let tag = release["tag"]
        .as_str()
        .or_else(|| release["tag_name"].as_str())
        .unwrap_or_default();
    let Some(version) = Version::parse(tag) else {
        return Ok(None);
    };
    let notes = match release["html_url"].as_str() {
        Some(page) => page.to_string(),
        None => format!("{PAGES}/{tag}"),
    };
    Ok(Some(Available {
        version,
        tag: tag.to_string(),
        notes,
    }))
}

/// This binary, when Ryter may replace it: one the release workflow built,
/// not a development build or one `cargo install` manages.
pub fn installed_binary() -> Result<PathBuf> {
    let exe = std::env::current_exe()
        .and_then(|p| p.canonicalize())
        .map_err(|e| Error::Io(format!("can't find this binary: {e}")))?;
    let cargo_bin = std::env::var_os("CARGO_HOME")
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|h| h.join(".cargo")))
        .map(|c| c.join("bin"));
    replaceable(&exe, cargo_bin.as_deref(), RELEASE_BUILD)?;
    Ok(exe)
}

/// Why `exe` isn't Ryter's to replace, if it isn't.
fn replaceable(exe: &Path, cargo_bin: Option<&Path>, release_build: bool) -> Result<()> {
    if !release_build {
        return Err(Error::Config(format!(
            "this Ryter at {} was built with cargo, not taken from a release; update it the \
             way you built it, or install the release: {INSTALL}",
            exe.display()
        )));
    }
    if is_dev_build(exe) {
        return Err(Error::Config(format!(
            "{} is a development build; build it again with cargo instead",
            exe.display()
        )));
    }
    let cargo_bin = cargo_bin.map(|b| b.canonicalize().unwrap_or_else(|_| b.to_path_buf()));
    if cargo_bin.is_some_and(|b| exe.starts_with(b)) {
        return Err(Error::Config(format!(
            "this Ryter was installed with cargo; update it the same way: cargo install --git \
             {SOURCE} ryter-cli"
        )));
    }
    Ok(())
}

/// A binary cargo built in a checkout: `…/target/[<triple>/]{debug,release}/`.
fn is_dev_build(exe: &Path) -> bool {
    let parts: Vec<String> = exe
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    parts.iter().enumerate().any(|(i, p)| {
        p == "target"
            && parts[i + 1..]
                .iter()
                .take(2)
                .any(|q| q == "debug" || q == "release")
    })
}

/// Which of Ryter's two programs a binary is: the TUI (`ryter`) or the
/// window (`ryter-gui`). Each comes in its own release archive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Program {
    /// `ryter`, the terminal program.
    Tui,
    /// `ryter-gui`, the window.
    Gui,
}

impl Program {
    /// The program `exe` is, by its file name.
    pub fn of(exe: &Path) -> Self {
        match exe.file_name().and_then(|n| n.to_str()) {
            Some("ryter-gui") => Self::Gui,
            _ => Self::Tui,
        }
    }

    /// Its file name.
    pub fn file(self) -> &'static str {
        match self {
            Self::Tui => "ryter",
            Self::Gui => "ryter-gui",
        }
    }

    /// The other one.
    fn other(self) -> Self {
        match self {
            Self::Tui => Self::Gui,
            Self::Gui => Self::Tui,
        }
    }

    /// Its release archive for this machine, and the binary's path in it.
    fn asset(self) -> Option<(String, String)> {
        let (name, target) = match self {
            Self::Tui => ("ryter", target()?),
            Self::Gui => ("ryter-gui", gui_target()?),
        };
        Some((
            format!("{name}-{target}.tar.gz"),
            format!("{name}-{target}/{name}"),
        ))
    }
}

/// What an update needs to know about the machine it runs on, for the
/// window: whether a TUI update may add it, whether there is a desktop to
/// show it on, and where its menu entry goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Machine {
    /// `[update] window`: whether a TUI update adds a missing window.
    pub window: WindowChoice,
    /// This update was asked for (`ryter update`, `/update`, Update now),
    /// so it may add a missing window. The launch check doesn't: it only
    /// says, once, that the window can be added ([`WINDOW_OFFER`]).
    pub adds_window: bool,
    /// A desktop session is running here (`XDG_CURRENT_DESKTOP`,
    /// `WAYLAND_DISPLAY` or `DISPLAY` is set).
    pub desktop: bool,
    /// Where the menu entry and icon go (`$XDG_DATA_HOME`, else
    /// `~/.local/share`), as install.sh puts them. `None` writes no entry.
    pub data: Option<PathBuf>,
    /// Refresh the desktop's menu and icon caches after writing the entry,
    /// where their tools are installed.
    pub caches: bool,
}

impl Machine {
    /// This machine, as its environment describes it.
    pub fn here(window: WindowChoice) -> Self {
        let set = |k: &str| std::env::var_os(k).is_some_and(|v| !v.is_empty());
        let desktop = ["XDG_CURRENT_DESKTOP", "WAYLAND_DISPLAY", "DISPLAY"]
            .into_iter()
            .any(set);
        let data = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| dirs::home_dir().map(|h| h.join(".local").join("share")));
        Self {
            window,
            adds_window: true,
            desktop,
            data,
            caches: true,
        }
    }
}

/// The window's desktop id: its menu entry and icon are named for it.
const APP_ID: &str = "systems.zypher.ryter";

/// What the launch check adds, once, when it updated the TUI and an update
/// asked for would also have added the missing window. The TUI and the
/// window both show it as it is.
pub const WINDOW_OFFER: &str = "The desktop window, ryter-gui, isn't installed beside Ryter, \
     and the update at launch doesn't add it on its own. To add it, run `ryter update` (or \
     /update, or Update now in the window's Settings → Updates). To stop this offer, set Add \
     the window to never in /settings → updates, or in the window's Settings → Updates. This \
     is said only once.";

/// What an install did beyond the program it replaced.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Installed {
    /// What to add about the other program, if anything.
    pub notes: Option<String>,
    /// The window is missing beside the TUI and an update asked for would
    /// have added it, but this one (the launch check) didn't.
    pub window_left_out: bool,
}

/// Download `avail`, check it, and put it in place of `exe`. The other
/// program, where it is installed beside `exe` (as install.sh puts them),
/// is updated with it; the TUI also adds the window where it is missing,
/// `machine` says it can run and the update was asked for
/// ([`Machine::adds_window`]). Returns what to add about that, if anything.
pub fn install(
    src: &Source,
    avail: &Available,
    exe: &Path,
    machine: &Machine,
) -> Result<Option<String>> {
    Ok(install_within(src, avail, exe, machine, PROBE_LIMIT)?.notes)
}

/// One install at a time in this process: the launch check's install and
/// `/update` or Update now run on threads of the same Ryter, and would
/// otherwise put the same programs and menu files in place at once.
static INSTALLING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// A staging file's name, `.ryter.update-<pid>-<n>-<name>`: no other call,
/// in this process or another, uses it.
fn staging_name(name: &str) -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    format!(
        ".ryter.update-{}-{}-{name}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

/// [`install`], giving each new binary `limit` to report its version.
fn install_within(
    src: &Source,
    avail: &Available,
    exe: &Path,
    machine: &Machine,
    limit: Duration,
) -> Result<Installed> {
    // A panic in another install leaves nothing this one relies on.
    let _one = INSTALLING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let program = Program::of(exe);
    let (asset, path) = program.asset().ok_or_else(|| {
        Error::Config(format!(
            "there's no prebuilt {} for {} {}",
            program.file(),
            std::env::consts::OS,
            std::env::consts::ARCH
        ))
    })?;
    let fetched = Fetched::new(src, avail)?;
    let sums = &fetched.sums;
    if sum_for(sums, &asset).is_err() {
        return Err(Error::Config(match program {
            Program::Tui => format!(
                "{} has no prebuilt Ryter for {} {} (releases are built for Linux on x86_64); \
                 build it from source: cargo install --git {SOURCE} ryter-cli",
                avail.tag,
                std::env::consts::OS,
                std::env::consts::ARCH
            ),
            Program::Gui => format!(
                "{} has no prebuilt window ({asset}); nothing was installed",
                avail.tag
            ),
        }));
    }
    let download = |asset: &str| fetched.download(asset);
    let tarball = download(&asset)?;
    replace_within(exe, &unpack(&tarball, &path)?, avail.version, limit)?;
    let mut notes = Vec::new();
    // The window updating itself keeps its menu entry in step with it.
    if program == Program::Gui {
        if let Err(note) = menu_entry(&tarball, exe, machine) {
            notes.push(note);
        }
    }
    let mut window_left_out = false;
    let other = program.other();
    let done = |notes: Vec<String>, window_left_out: bool| Installed {
        notes: joined(notes),
        window_left_out,
    };
    let Some(beside) = exe.parent().map(|d| d.join(other.file())) else {
        return Ok(done(notes, false));
    };
    let Some((asset, path)) = other.asset() else {
        return Ok(done(notes, false));
    };
    match std::fs::symlink_metadata(&beside) {
        // Only a plain file: a link points at a copy installed some other way.
        Ok(meta) if meta.file_type().is_file() => {
            // A companion that can't run here (the window on a machine
            // without WebKitGTK: a server, a container) is left alone,
            // quietly: its update would fail the same way, every time.
            if probe(&beside, limit).is_err() {
                return Ok(done(notes, false));
            }
            if sum_for(sums, &asset).is_err() {
                notes.push(format!(
                    "{} has no {} for this machine, so {} stays as it was",
                    avail.tag,
                    other.file(),
                    beside.display()
                ));
                return Ok(done(notes, false));
            }
            let updated = download(&asset).and_then(|tarball| {
                replace_within(&beside, &unpack(&tarball, &path)?, avail.version, limit)?;
                Ok(tarball)
            });
            match updated {
                Ok(tarball) => {
                    notes.push(format!(
                        "{} {} is installed beside it",
                        other.file(),
                        avail.version
                    ));
                    if other == Program::Gui {
                        if let Err(note) = menu_entry(&tarball, &beside, machine) {
                            notes.push(note);
                        }
                    }
                }
                Err(e) => notes.push(format!("{} couldn't be updated: {e}", beside.display())),
            }
        }
        // Only the TUI adds the window; the window never adds the TUI.
        // Only an update asked for adds it: the launch check says it can.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && program == Program::Tui => {
            let wanted = machine.window == WindowChoice::Auto
                && machine.desktop
                && sum_for(sums, &asset).is_ok();
            if wanted && !machine.adds_window {
                window_left_out = true;
            } else if wanted {
                notes.extend(add_window(
                    &beside,
                    &asset,
                    &path,
                    avail.version,
                    machine,
                    limit,
                    &download,
                ));
            }
        }
        _ => {}
    }
    Ok(done(notes, window_left_out))
}

/// A release's signed sums, checked against the release key, and the
/// client to download its archives with.
struct Fetched {
    client: reqwest::blocking::Client,
    base: String,
    sums: Vec<u8>,
}

impl Fetched {
    fn new(src: &Source, avail: &Available) -> Result<Self> {
        let key = public_key(&src.key)?;
        let client = client(Duration::from_secs(300))?;
        let base = format!("{}/{}", src.downloads, avail.tag);
        let sums = get(&client, &format!("{base}/SHA256SUMS"), 64 << 10)?;
        // Releases before 0.9.0 aren't signed.
        let sig = get(&client, &format!("{base}/SHA256SUMS.sig"), 4 << 10).map_err(|_| {
            Error::Config(format!(
                "{} isn't signed (it has no SHA256SUMS.sig); nothing was installed",
                avail.tag
            ))
        })?;
        verify(&key, &sums, &sig)?;
        Ok(Self { client, base, sums })
    }

    /// The archive `asset`, once it matches the signed sums.
    fn download(&self, asset: &str) -> Result<Vec<u8>> {
        let want = sum_for(&self.sums, asset)?;
        let tarball = get(&self.client, &format!("{}/{asset}", self.base), 200 << 20)?;
        if hex(&Sha256::digest(&tarball)) != want {
            return Err(Error::Config(format!(
                "{asset} doesn't match its checksum; nothing was installed"
            )));
        }
        Ok(tarball)
    }
}

/// An update asked for, with no newer release: the window added beside the
/// TUI at `exe` from `avail`, the release this TUI is, where it is missing
/// and `machine` would add it. What to say about it, if anything.
fn add_missing_window(
    src: &Source,
    avail: &Available,
    exe: &Path,
    machine: &Machine,
    limit: Duration,
) -> Option<String> {
    let wanted = Program::of(exe) == Program::Tui
        && machine.adds_window
        && machine.window == WindowChoice::Auto
        && machine.desktop;
    let gui = exe.parent()?.join(Program::Gui.file());
    let missing = matches!(
        std::fs::symlink_metadata(&gui),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound
    );
    let (asset, path) = Program::Gui.asset()?;
    if !wanted || !missing {
        return None;
    }
    let _one = INSTALLING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let fetched = match Fetched::new(src, avail) {
        Ok(f) => f,
        Err(e) => return Some(format!("the window wasn't added: {e}")),
    };
    // A release without the window: nothing to add, nothing to say.
    sum_for(&fetched.sums, &asset).ok()?;
    add_window(&gui, &asset, &path, avail.version, machine, limit, &|a| {
        fetched.download(a)
    })
}

fn joined(notes: Vec<String>) -> Option<String> {
    (!notes.is_empty()).then(|| notes.join("; "))
}

/// Add the window at `gui`, where nothing is: downloaded, checked, and
/// run once (it links WebKitGTK, which a desktop may lack) before it is put
/// in place. What happened, to tell the user.
fn add_window(
    gui: &Path,
    asset: &str,
    path: &str,
    version: Version,
    machine: &Machine,
    limit: Duration,
    download: &dyn Fn(&str) -> Result<Vec<u8>>,
) -> Option<String> {
    let dir = gui.parent()?;
    let tarball = match download(asset) {
        Ok(t) => t,
        Err(e) => return Some(format!("the window wasn't added: {e}")),
    };
    let binary = match unpack(&tarball, path) {
        Ok(b) => b,
        Err(e) => return Some(format!("the window wasn't added: {e}")),
    };
    let tmp = match stage_checked(dir, &binary, version, limit, gui) {
        Ok(tmp) => tmp,
        // Only a window that wouldn't run points at WebKitGTK.
        Err(Staging::DidntRun(e)) => {
            return Some(format!(
                "the window wasn't added: it didn't start here ({e}). It needs WebKitGTK 4.1, \
                 which most desktops have; once that is installed, add it with: {}",
                install_with_window(dir)
            ));
        }
        Err(Staging::Other(e)) => return Some(format!("the window wasn't added: {e}")),
    };
    // A link never replaces anything: if something appeared at `gui`
    // meanwhile, it stays and the window isn't added.
    let placed = match std::fs::hard_link(&tmp, gui) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Err(e),
        // A file system without links: rename, if the place is still free.
        Err(e) => match std::fs::symlink_metadata(gui) {
            Err(gone) if gone.kind() == std::io::ErrorKind::NotFound => std::fs::rename(&tmp, gui),
            _ => Err(e),
        },
    };
    let _ = std::fs::remove_file(&tmp);
    if let Err(e) = placed {
        return Some(format!(
            "the window wasn't added: couldn't put it at {}: {e}",
            gui.display()
        ));
    }
    Some(match menu_entry(&tarball, gui, machine) {
        Ok(true) => {
            format!("ryter-gui {version} is added beside it, with Ryter in your applications menu")
        }
        Ok(false) => format!("ryter-gui {version} is added beside it"),
        Err(note) => format!("ryter-gui {version} is added beside it; {note}"),
    })
}

/// The install script, adding the window beside Ryter in `dir`.
fn install_with_window(dir: &Path) -> String {
    format!(
        "curl -fsSL https://codevault.sh/zypher-systems/Ryter/raw/main/install.sh | \
         RYTER_GUI=1 RYTER_INSTALL_DIR={} sh",
        sh_quoted(dir)
    )
}

/// Write the window's menu entry and icon from its release archive, as
/// install.sh does: the entry runs `gui` by its full path. `Ok(false)`:
/// there is nowhere to write it. `Err`: why there is no entry, to say.
fn menu_entry(tarball: &[u8], gui: &Path, machine: &Machine) -> std::result::Result<bool, String> {
    let (Some(data), Some(target)) = (&machine.data, gui_target()) else {
        return Ok(false);
    };
    let dir = gui.parent().unwrap_or(Path::new("/"));
    // What the entry's quoting can't carry plainly gets no entry; install.sh
    // refuses the same characters.
    let Some(dir_text) = dir
        .to_str()
        .filter(|d| !d.contains(['"', '`', '$', '\\', '|', '&', '%', '\n']))
    else {
        return Err(format!(
            "no menu entry: the install folder's name has a character a menu entry can't \
             hold ({}); run {}",
            dir.display(),
            gui.display()
        ));
    };
    let failed = |e: String| format!("the menu entry wasn't written: {e}");
    let folder = format!("ryter-gui-{target}");
    let entry = unpack(tarball, &format!("{folder}/{APP_ID}.desktop"))
        .map_err(|e| failed(e.to_string()))?;
    let icon =
        unpack(tarball, &format!("{folder}/{APP_ID}.png")).map_err(|e| failed(e.to_string()))?;
    let entry = String::from_utf8(entry).map_err(|e| failed(e.to_string()))?;
    let entry: String = entry
        .split_inclusive('\n')
        .map(|line| match line.strip_prefix("Exec=ryter-gui") {
            Some(rest) => format!("Exec=\"{dir_text}/ryter-gui\"{rest}"),
            None => line.to_string(),
        })
        .collect();
    let apps = data.join("applications");
    let icons = data.join("icons").join("hicolor");
    let icon_dir = icons.join("256x256").join("apps");
    for d in [&apps, &icon_dir] {
        std::fs::create_dir_all(d).map_err(|e| failed(format!("{}: {e}", d.display())))?;
    }
    put_file(&apps.join(format!("{APP_ID}.desktop")), entry.as_bytes()).map_err(failed)?;
    put_file(&icon_dir.join(format!("{APP_ID}.png")), &icon).map_err(failed)?;
    if machine.caches {
        quietly(
            "update-desktop-database",
            &[OsStr::new("-q"), apps.as_os_str()],
        );
        quietly(
            "gtk-update-icon-cache",
            &[OsStr::new("-q"), OsStr::new("-t"), icons.as_os_str()],
        );
    }
    Ok(true)
}

/// `bytes` at `dest`, readable by everyone (0644), through a new file
/// beside it and a rename, so no link at the staging name is followed.
fn put_file(dest: &Path, bytes: &[u8]) -> std::result::Result<(), String> {
    use std::io::Write;
    let dir = dest.parent().unwrap_or(Path::new("."));
    let name = dest
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = dir.join(staging_name(&name));
    let written = (|| {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        f.write_all(bytes)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            f.set_permissions(std::fs::Permissions::from_mode(0o644))?;
        }
        drop(f);
        std::fs::rename(&tmp, dest)
    })();
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("{}: {e}", dest.display()));
    }
    Ok(())
}

/// Run `program` with `args` where it is installed, and ignore how it went.
fn quietly(program: &str, args: &[&OsStr]) {
    use std::process::Stdio;
    let _ = std::process::Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// What `ryter update`, `/update` and the window's Update now do: check for
/// a newer release and install it (the window too, by `window`). Returns
/// what to tell the user. A cargo build is refused with how to update it.
pub fn run_now(window: WindowChoice) -> Result<String> {
    now_with(
        &Source::new(),
        Version::current(),
        installed_binary,
        RELEASE_BUILD,
        &Machine::here(window),
    )
}

/// [`run_now`], with what it depends on passed in.
fn now_with(
    src: &Source,
    current: Version,
    exe: impl FnOnce() -> Result<PathBuf>,
    release_build: bool,
    machine: &Machine,
) -> Result<String> {
    let newest = latest(src)?;
    let Some(avail) = newest.clone().filter(|avail| avail.version > current) else {
        let said = format!("Ryter {current} is the latest release");
        // Nothing newer, but a missing window is still added, from the
        // release this TUI is: the launch check offers it this way.
        let this = newest.filter(|avail| avail.version == current && release_build);
        let added = this.and_then(|this| {
            let exe = exe().ok()?;
            add_missing_window(src, &this, &exe, machine, PROBE_LIMIT)
        });
        return Ok(match added {
            Some(note) => format!("{said} ({note})"),
            None => said,
        });
    };
    if !release_build {
        return Err(Error::Config(built_with_cargo(&avail, current)));
    }
    let done = install_within(src, &avail, &exe()?, machine, PROBE_LIMIT)?;
    Ok(installed(&avail, done.notes))
}

/// What to say once `avail` is installed.
fn installed(avail: &Available, also: Option<String>) -> String {
    format!(
        "Ryter {} is installed{}. Restart Ryter to use it. What's new: {}",
        avail.version,
        also.map(|a| format!(" ({a})")).unwrap_or_default(),
        avail.notes
    )
}

/// The launch check's own file, `update.json`: when it last checked
/// (`checked`), and whether it has offered the window (`window_offered`).
fn state(home: &Path) -> serde_json::Value {
    std::fs::read_to_string(home.join("update.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .filter(serde_json::Value::is_object)
        .unwrap_or_else(|| serde_json::json!({}))
}

/// `state` with `key` set to `value`, written back.
fn remember(home: &Path, key: &str, value: serde_json::Value) {
    let mut state = state(home);
    state[key] = value;
    let _ = std::fs::create_dir_all(home);
    let _ = std::fs::write(home.join("update.json"), state.to_string());
}

/// When it last checked, and whether the launch check is due.
fn due(home: &Path, now: u64) -> bool {
    let last = state(home)["checked"].as_u64();
    // Never checked is due, whatever the clock says.
    last.is_none_or(|last| now.saturating_sub(last) >= CHECK_EVERY_SECS)
}

fn record(home: &Path, now: u64) {
    remember(home, "checked", now.into());
}

/// [`WINDOW_OFFER`], the first time only.
fn window_offer(home: &Path) -> Option<&'static str> {
    if state(home)["window_offered"] == true {
        return None;
    }
    remember(home, "window_offered", true.into());
    Some(WINDOW_OFFER)
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// The launch check: at most once a day, by `mode`. Returns what to tell the
/// user, if anything. A check that fails (offline, say) says nothing and is
/// tried again next launch. A development build never checks.
pub fn on_launch(home: &Path, mode: UpdateMode, window: WindowChoice) -> Option<String> {
    if std::env::current_exe().is_ok_and(|exe| is_dev_build(&exe)) {
        return None;
    }
    let src = Source::new();
    let current = Version::current();
    // The launch check updates a window already installed, but adds none.
    let machine = Machine {
        adds_window: false,
        ..Machine::here(window)
    };
    launch(
        home,
        mode,
        &machine,
        &src,
        current,
        installed_binary,
        now(),
        RELEASE_BUILD,
    )
}

/// [`on_launch`], with what it depends on passed in.
#[allow(clippy::too_many_arguments)]
fn launch(
    home: &Path,
    mode: UpdateMode,
    machine: &Machine,
    src: &Source,
    current: Version,
    exe: impl FnOnce() -> Result<PathBuf>,
    now: u64,
    release_build: bool,
) -> Option<String> {
    if mode == UpdateMode::Off || !due(home, now) {
        return None;
    }
    let found = check(src, current).ok()?;
    record(home, now);
    let avail = found?;
    Some(match mode {
        // A cargo build is told it's out, and how to update it.
        _ if !release_build => built_with_cargo(&avail, current),
        UpdateMode::Install => {
            match exe().and_then(|exe| install_within(src, &avail, &exe, machine, PROBE_LIMIT)) {
                Ok(done) => {
                    let said = installed(&avail, done.notes);
                    match done.window_left_out.then(|| window_offer(home)).flatten() {
                        Some(offer) => format!("{said} {offer}"),
                        None => said,
                    }
                }
                Err(e) => format!(
                    "Ryter {} is out (you have {current}), but it couldn't be installed: {e}",
                    avail.version
                ),
            }
        }
        _ => format!(
            "Ryter {} is out (you have {current}). `ryter update` installs it. What's new: {}",
            avail.version, avail.notes
        ),
    })
}

/// The release asset's target for this machine.
fn target() -> Option<&'static str> {
    match (std::env::consts::ARCH, std::env::consts::OS) {
        ("x86_64", "linux") => Some("x86_64-unknown-linux-musl"),
        ("aarch64", "linux") => Some("aarch64-unknown-linux-musl"),
        ("x86_64", "macos") => Some("x86_64-apple-darwin"),
        ("aarch64", "macos") => Some("aarch64-apple-darwin"),
        _ => None,
    }
}

/// The window's release archive target for this machine: a glibc build,
/// since it links WebKitGTK.
fn gui_target() -> Option<&'static str> {
    match (std::env::consts::ARCH, std::env::consts::OS) {
        ("x86_64", "linux") => Some("x86_64-unknown-linux-gnu"),
        _ => None,
    }
}

fn client(timeout: Duration) -> Result<reqwest::blocking::Client> {
    reqwest::blocking::Client::builder()
        .user_agent(format!("ryter/{}", Version::current()))
        .connect_timeout(Duration::from_secs(10))
        .timeout(timeout)
        .build()
        .map_err(|e| Error::Io(e.to_string()))
}

/// `url`'s body, refusing more than `max` bytes.
fn get(client: &reqwest::blocking::Client, url: &str, max: u64) -> Result<Vec<u8>> {
    let resp = client
        .get(url)
        .send()
        .and_then(reqwest::blocking::Response::error_for_status)
        .map_err(|e| Error::Io(format!("{url}: {e}")))?;
    let mut body = Vec::new();
    resp.take(max + 1)
        .read_to_end(&mut body)
        .map_err(|e| Error::Io(format!("{url}: {e}")))?;
    if body.len() as u64 > max {
        return Err(Error::Io(format!("{url} is larger than expected")));
    }
    Ok(body)
}

fn public_key(b64: &str) -> Result<VerifyingKey> {
    let no_key = || {
        Error::Config(
            "this build has no release key to check updates with; install with the script: \
             curl -fsSL https://codevault.sh/zypher-systems/Ryter/raw/main/install.sh | sh"
                .into(),
        )
    };
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b64.trim())
        .map_err(|_| no_key())?;
    let bytes: [u8; 32] = bytes.try_into().map_err(|_| no_key())?;
    VerifyingKey::from_bytes(&bytes).map_err(|_| no_key())
}

/// `sums` signed with `key`; `sig` is the signature in base64.
fn verify(key: &VerifyingKey, sums: &[u8], sig: &[u8]) -> Result<()> {
    let refused = || {
        Error::Config(
            "the release's signature doesn't match Ryter's release key; nothing was installed"
                .into(),
        )
    };
    let sig = std::str::from_utf8(sig).map_err(|_| refused())?;
    let sig = base64::engine::general_purpose::STANDARD
        .decode(sig.trim())
        .map_err(|_| refused())?;
    let sig = Signature::from_slice(&sig).map_err(|_| refused())?;
    key.verify_strict(sums, &sig).map_err(|_| refused())
}

/// `asset`'s sum in `SHA256SUMS` (`<hex>  <name>` lines).
fn sum_for(sums: &[u8], asset: &str) -> Result<String> {
    String::from_utf8_lossy(sums)
        .lines()
        .find_map(|line| {
            let mut words = line.split_whitespace();
            let sum = words.next()?;
            let name = words.next()?.trim_start_matches('*');
            (name == asset).then(|| sum.to_ascii_lowercase())
        })
        .ok_or_else(|| Error::Config(format!("{asset} isn't in the release's SHA256SUMS")))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The file at `path` in the gzipped tarball.
fn unpack(tarball: &[u8], path: &str) -> Result<Vec<u8>> {
    let bad = |e: std::io::Error| Error::Io(format!("the download didn't unpack: {e}"));
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(tarball));
    for entry in archive.entries().map_err(bad)? {
        let mut entry = entry.map_err(bad)?;
        if entry.header().entry_type().is_file() && entry.path().map_err(bad)? == Path::new(path) {
            let mut out = Vec::new();
            entry
                .by_ref()
                .take(200 << 20)
                .read_to_end(&mut out)
                .map_err(bad)?;
            return Ok(out);
        }
    }
    Err(Error::Config(format!("the download has no {path}")))
}

/// How long a new binary has to report its version.
const PROBE_LIMIT: Duration = Duration::from_secs(10);

/// How much of its output is read.
const PROBE_OUTPUT: usize = 4 << 10;

/// Put `binary` in place of `exe`, once it runs and reports `version`
/// within `limit`. The swap is a rename in the same folder, so a running
/// Ryter isn't disturbed.
fn replace_within(exe: &Path, binary: &[u8], version: Version, limit: Duration) -> Result<()> {
    let dir = exe
        .parent()
        .ok_or_else(|| Error::Config(format!("{} has no folder", exe.display())))?;
    let tmp = stage(dir, binary, version, limit, exe)?;
    std::fs::rename(&tmp, exe).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        Error::Io(format!("couldn't put the update in place: {e}"))
    })
}

/// `binary`, written to a new file in `dir` and run once: it must report
/// `version` within `limit`. Returns that file, ready to go in place of
/// `exe`; on any failure nothing is left behind.
fn stage(
    dir: &Path,
    binary: &[u8],
    version: Version,
    limit: Duration,
    exe: &Path,
) -> Result<PathBuf> {
    stage_checked(dir, binary, version, limit, exe).map_err(Staging::into_error)
}

/// Why [`stage`] failed: the new binary didn't run here (a library it
/// needs is missing, say), or something else did (the write, its version).
enum Staging {
    DidntRun(Error),
    Other(Error),
}

impl Staging {
    fn into_error(self) -> Error {
        match self {
            Staging::DidntRun(e) | Staging::Other(e) => e,
        }
    }
}

/// [`stage`], saying whether the new binary failed to run.
fn stage_checked(
    dir: &Path,
    binary: &[u8],
    version: Version,
    limit: Duration,
    exe: &Path,
) -> std::result::Result<PathBuf, Staging> {
    clear_leftovers(dir);
    let tmp = dir.join(staging_name(Program::of(exe).file()));
    // A new name every call: create it, and refuse whatever is there.
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .and_then(|mut f| {
            use std::io::Write;
            f.write_all(binary)
        });
    if let Err(e) = written {
        if e.kind() != std::io::ErrorKind::AlreadyExists {
            let _ = std::fs::remove_file(&tmp);
        }
        return Err(Staging::Other(Error::Config(match e.kind() {
            std::io::ErrorKind::PermissionDenied => format!(
                "Ryter can't write to {}. Update it as the account that installed it: {}",
                dir.display(),
                install_into(dir)
            ),
            _ => format!("couldn't write the update to {}: {e}", dir.display()),
        })));
    }
    let checked = (|| {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))
                .map_err(|e| Staging::Other(Error::Io(e.to_string())))?;
        }
        let said = probe(&tmp, limit).map_err(Staging::DidntRun)?;
        if said.split_whitespace().nth(1) != Some(&version.to_string()) {
            return Err(Staging::Other(Error::Config(format!(
                "the new binary reported {:?}, not version {version}; nothing was installed",
                said.trim()
            ))));
        }
        Ok(())
    })();
    match checked {
        Ok(()) => Ok(tmp),
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

/// What `binary --version` prints, within `limit`.
///
/// Nothing it does can hold the update up. It gets no input, so it can't
/// read the terminal. Its output is read up to [`PROBE_OUTPUT`] by a reader
/// that is never waited on: a flood ends when that reader stops, and a
/// child left holding the output open doesn't block. Past `limit`, it and
/// everything it started (its own process group) are killed and reaped.
/// `Command::output` had no deadline: a signed binary that hung on
/// `--version` hung `ryter update`, and the update file stayed behind.
fn probe(binary: &Path, limit: Duration) -> Result<String> {
    use std::process::Stdio;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    let mut cmd = std::process::Command::new(binary);
    cmd.arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    // "Text file busy": the file is still open for writing somewhere. Ryter
    // closed it, but a process another thread started at that moment holds
    // a copy of the handle until it has loaded its own program, a few
    // milliseconds later. Wait that out rather than refuse a good update.
    let busy_until = Instant::now() + limit.min(Duration::from_secs(2));
    let mut child = loop {
        match cmd.spawn() {
            Ok(child) => break child,
            Err(e)
                if e.kind() == std::io::ErrorKind::ExecutableFileBusy
                    && Instant::now() < busy_until =>
            {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => {
                return Err(Error::Config(format!("the new binary didn't run: {e}")));
            }
        }
    };
    let said = Arc::new(Mutex::new(Vec::new()));
    let ended = Arc::new(AtomicBool::new(false));
    if let Some(mut out) = child.stdout.take() {
        let (said, ended) = (said.clone(), ended.clone());
        std::thread::spawn(move || {
            let mut chunk = [0u8; 1024];
            while let Ok(n @ 1..) = out.read(&mut chunk) {
                let Ok(mut said) = said.lock() else { break };
                said.extend_from_slice(&chunk[..n]);
                if said.len() >= PROBE_OUTPUT {
                    break;
                }
            }
            ended.store(true, Ordering::Release);
        });
    }
    let until = Instant::now() + limit;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                end_group(&mut child);
                return Err(Error::Config(format!(
                    "the new binary didn't report its version within {} s; nothing was installed",
                    limit.as_secs_f32()
                )));
            }
        }
    };
    // Its output is in the pipe by now; a child of its own may hold the
    // pipe open, so don't wait for the end for long.
    let grace = Instant::now() + Duration::from_millis(500);
    while !ended.load(Ordering::Acquire) && Instant::now() < grace {
        std::thread::sleep(Duration::from_millis(10));
    }
    if !status.success() {
        return Err(Error::Config(format!(
            "the new binary failed ({status}); nothing was installed"
        )));
    }
    let said = said.lock().map(|s| s.clone()).unwrap_or_default();
    Ok(String::from_utf8_lossy(&said[..said.len().min(PROBE_OUTPUT)]).into_owned())
}

/// Kill a probe that ran out of time, and everything it started, then reap
/// it. The group is killed while its leader is unreaped, so its id can't
/// have passed to another process.
fn end_group(child: &mut std::process::Child) {
    #[cfg(unix)]
    {
        let group = rustix::process::Pid::from_child(child);
        let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Update files an interrupted update left in `dir` (Ryter quit mid-way),
/// once they are an hour old: a newer one may be another Ryter's, at work.
fn clear_leftovers(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let stale = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > Duration::from_secs(60 * 60));
        if stale
            && entry
                .file_name()
                .to_string_lossy()
                .starts_with(".ryter.update-")
        {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};
    use std::io::Write;
    use tempfile::TempDir;

    /// A machine with no desktop and nowhere for a menu entry: no update
    /// adds the window, and nothing is written outside the install folder.
    fn quiet() -> Machine {
        Machine {
            window: WindowChoice::Auto,
            adds_window: true,
            desktop: false,
            data: None,
            caches: false,
        }
    }

    fn signing_key() -> SigningKey {
        SigningKey::from_bytes(&[7u8; 32])
    }

    fn b64(bytes: &[u8]) -> String {
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }

    /// A release's tarball holding `ryter-<target>/ryter`: a script that
    /// reports `version`.
    fn tarball(target: &str, version: &str) -> Vec<u8> {
        tarball_of(target, &format!("#!/bin/sh\necho 'ryter {version}'\n"))
    }

    /// A release's tarball holding `ryter-<target>/ryter` as `script`.
    fn tarball_of(target: &str, script: &str) -> Vec<u8> {
        tarball_named("ryter", target, script)
    }

    /// A release's tarball holding `<name>-<target>/<name>` as `script`.
    fn tarball_named(name: &str, target: &str, script: &str) -> Vec<u8> {
        let mut tar = tar::Builder::new(Vec::new());
        let mut header = tar::Header::new_gnu();
        header.set_size(script.len() as u64);
        header.set_mode(0o755);
        header.set_cksum();
        tar.append_data(
            &mut header,
            format!("{name}-{target}/{name}"),
            script.as_bytes(),
        )
        .unwrap();
        let tar = tar.into_inner().unwrap();
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gz.write_all(&tar).unwrap();
        gz.finish().unwrap()
    }

    /// A release server on a local port: `/latest`, and files under
    /// `/download/<tag>/`. Returns its base URL.
    fn serve(files: Vec<(String, Vec<u8>)>) -> String {
        use std::io::{BufRead, BufReader};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                let _ = reader.read_line(&mut line);
                loop {
                    let mut h = String::new();
                    if reader.read_line(&mut h).unwrap_or(0) == 0 || h == "\r\n" {
                        break;
                    }
                }
                let path = line.split_whitespace().nth(1).unwrap_or("").to_string();
                let mut stream = stream;
                match files.iter().find(|(p, _)| *p == path) {
                    Some((_, body)) => {
                        let _ = write!(
                            stream,
                            "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = stream.write_all(body);
                    }
                    None => {
                        let _ = stream.write_all(
                            b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
                        );
                    }
                }
            }
        });
        url
    }

    /// A release's files: (path, body).
    type Files = Vec<(String, Vec<u8>)>;

    /// A change to a release, to see it refused: what the error must say.
    type Tamper = (&'static str, Box<dyn Fn(&mut Files)>);

    /// A signed release of `version` for this machine, served locally.
    fn release(version: &str, tamper: impl Fn(&mut Files)) -> Source {
        let target = target().expect("a supported test machine");
        let tag = format!("v{version}");
        let asset = format!("ryter-{target}.tar.gz");
        let tgz = tarball(target, version);
        let sums = format!("{}  {asset}\n", hex(&Sha256::digest(&tgz)));
        let sig = b64(&signing_key().sign(sums.as_bytes()).to_bytes());
        let latest = serde_json::json!({
            "tag_name": tag,
            "html_url": format!("https://example.test/releases/{tag}"),
            "draft": false,
            "prerelease": false,
        });
        let mut files = vec![
            ("/latest".to_string(), latest.to_string().into_bytes()),
            (format!("/download/{tag}/SHA256SUMS"), sums.into_bytes()),
            (format!("/download/{tag}/SHA256SUMS.sig"), sig.into_bytes()),
            (format!("/download/{tag}/{asset}"), tgz),
        ];
        tamper(&mut files);
        let url = serve(files);
        Source {
            latest: format!("{url}/latest"),
            downloads: format!("{url}/download"),
            key: b64(signing_key().verifying_key().as_bytes()),
        }
    }

    /// An installed `ryter` 0.1.0 in a folder of its own.
    fn installed() -> (TempDir, PathBuf) {
        let dir = TempDir::new().unwrap();
        let exe = dir.path().join("ryter");
        std::fs::write(&exe, "#!/bin/sh\necho 'ryter 0.1.0'\n").unwrap();
        (dir, exe)
    }

    /// The PEM `openssl pkey -pubout` writes, made here from a known key.
    fn pem_of(key: &VerifyingKey) -> String {
        let mut der = vec![
            0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
        ];
        der.extend_from_slice(key.as_bytes());
        format!(
            "-----BEGIN PUBLIC KEY-----\n{}\n-----END PUBLIC KEY-----\n",
            b64(&der)
        )
    }

    /// The key file's PEM gives the raw key; a placeholder gives none.
    #[test]
    fn the_release_key_is_read_from_its_pem() {
        let key = signing_key().verifying_key();
        assert_eq!(key_from_pem(&pem_of(&key)), Some(b64(key.as_bytes())));
        assert_eq!(key_from_pem("# not yet\n"), None);
        assert_eq!(
            key_from_pem("-----BEGIN PUBLIC KEY-----\nAAAA\n-----END PUBLIC KEY-----\n"),
            None
        );
    }

    /// The committed release key parses, so a release build can check
    /// updates: a placeholder or a damaged file fails here, not in a user's
    /// `ryter update`.
    #[test]
    fn the_release_key_is_in_place() {
        let key = key_from_pem(RELEASE_KEY_PEM).expect("release/ryter-release.pub.pem");
        assert!(public_key(&key).is_ok());
    }

    /// What the release workflow does, `openssl pkeyutl -sign -rawin`, is
    /// what Ryter verifies. Opt in: `RYTER_OPENSSL=1`, with openssl 3 on
    /// `PATH`.
    #[test]
    #[ignore = "set RYTER_OPENSSL=1; needs openssl 3"]
    fn openssl_signatures_verify() {
        if std::env::var("RYTER_OPENSSL").as_deref() != Ok("1") {
            return;
        }
        let dir = TempDir::new().unwrap();
        let run = |args: &[&str]| {
            let ok = std::process::Command::new("openssl")
                .args(args)
                .current_dir(dir.path())
                .status()
                .unwrap()
                .success();
            assert!(ok, "openssl {args:?}");
        };
        run(&["genpkey", "-algorithm", "ed25519", "-out", "k.pem"]);
        run(&["pkey", "-in", "k.pem", "-pubout", "-out", "k.pub.pem"]);
        std::fs::write(dir.path().join("SHA256SUMS"), "abc  ryter-x.tar.gz\n").unwrap();
        run(&[
            "pkeyutl",
            "-sign",
            "-inkey",
            "k.pem",
            "-rawin",
            "-in",
            "SHA256SUMS",
            "-out",
            "sig",
        ]);
        let pem = std::fs::read_to_string(dir.path().join("k.pub.pem")).unwrap();
        let key = public_key(&key_from_pem(&pem).expect("openssl's PEM")).unwrap();
        let sums = std::fs::read(dir.path().join("SHA256SUMS")).unwrap();
        let sig = b64(&std::fs::read(dir.path().join("sig")).unwrap());
        verify(&key, &sums, sig.as_bytes()).unwrap();
        assert!(verify(&key, b"other", sig.as_bytes()).is_err());
    }

    #[test]
    fn versions_compare_as_numbers() {
        assert_eq!(Version::parse("v0.10.0"), Some(Version(0, 10, 0)));
        assert!(Version::parse("v0.10.0") > Version::parse("0.9.9"));
        assert_eq!(Version::parse("v1.0.0-rc1"), None);
        assert_eq!(Version::parse("1.2"), None);
        assert_eq!(Version::current().to_string(), env!("CARGO_PKG_VERSION"));
    }

    /// The whole path: a newer signed release is found, checked, unpacked,
    /// run, and swapped in. An older or equal one isn't offered.
    #[test]
    fn a_signed_release_is_installed() {
        let src = release("9.9.9", |_| {});
        let avail = check(&src, Version(0, 1, 0)).unwrap().expect("newer");
        assert_eq!(avail.version, Version(9, 9, 9));
        assert_eq!(avail.notes, "https://example.test/releases/v9.9.9");
        assert_eq!(check(&src, Version(9, 9, 9)).unwrap(), None);
        let (dir, exe) = installed();
        install(&src, &avail, &exe, &quiet()).unwrap();
        let out = std::process::Command::new(&exe)
            .arg("--version")
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "ryter 9.9.9");
        let left: Vec<_> = std::fs::read_dir(dir.path()).unwrap().flatten().collect();
        assert_eq!(left.len(), 1, "no update file left behind");
    }

    /// A downloaded program still open for writing somewhere can't be run
    /// yet ("Text file busy"). That lasts only until whoever holds it lets
    /// go, so the probe waits it out. Refusing at once failed good updates
    /// when another thread happened to start a process at that moment.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_program_still_being_written_is_waited_for() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::TempDir::new().unwrap();
        let exe = dir.path().join("new");
        std::fs::write(&exe, "#!/bin/sh\necho ryter 9.9.9\n").unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        // Held open for writing, and let go a moment later.
        let held = std::fs::OpenOptions::new().write(true).open(&exe).unwrap();
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(150));
            drop(held);
        });
        let said = probe(&exe, Duration::from_secs(5)).expect("waited for the file");
        assert_eq!(said.trim(), "ryter 9.9.9");
        release.join().unwrap();
        // Held for as long as the probe may take: it gives up and says why.
        let held = std::fs::OpenOptions::new().write(true).open(&exe).unwrap();
        let err = probe(&exe, Duration::from_millis(200)).unwrap_err();
        assert!(err.to_string().contains("didn't run"), "{err}");
        drop(held);
    }

    /// Nothing is installed unless the signature, the sum, and the binary
    /// itself all check out. The installed binary is untouched each time.
    #[test]
    fn a_release_that_doesnt_check_out_is_refused() {
        let tag = "/download/v9.9.9";
        let cases: Vec<Tamper> = vec![
            (
                "signature",
                Box::new(move |f| {
                    let other = SigningKey::from_bytes(&[9u8; 32]);
                    let sums = f
                        .iter()
                        .find(|(p, _)| p.ends_with("SHA256SUMS"))
                        .unwrap()
                        .1
                        .clone();
                    let forged = b64(&other.sign(&sums).to_bytes());
                    f.iter_mut().find(|(p, _)| p.ends_with(".sig")).unwrap().1 =
                        forged.into_bytes();
                }),
            ),
            (
                "isn't signed",
                Box::new(move |f| f.retain(|(p, _)| !p.ends_with(".sig"))),
            ),
            (
                "no prebuilt Ryter for",
                Box::new(move |f| {
                    // Signed, but for another machine only.
                    let sums = format!("{}  ryter-sparc-unknown-plan9.tar.gz\n", "0".repeat(64));
                    let sig = b64(&signing_key().sign(sums.as_bytes()).to_bytes());
                    for (p, body) in f.iter_mut() {
                        if p.ends_with("SHA256SUMS") {
                            *body = sums.clone().into_bytes();
                        } else if p.ends_with(".sig") {
                            *body = sig.clone().into_bytes();
                        }
                    }
                }),
            ),
            (
                "checksum",
                Box::new(move |f| {
                    let target = target().unwrap();
                    f.iter_mut()
                        .find(|(p, _)| *p == format!("{tag}/ryter-{target}.tar.gz"))
                        .unwrap()
                        .1 = tarball(target, "9.9.9").into_iter().chain([0u8]).collect();
                }),
            ),
            (
                "reported",
                Box::new(move |f| {
                    // Signed and summed, but the binary is the wrong version.
                    let target = target().unwrap();
                    let tgz = tarball(target, "6.6.6");
                    let sums = format!("{}  ryter-{target}.tar.gz\n", hex(&Sha256::digest(&tgz)));
                    let sig = b64(&signing_key().sign(sums.as_bytes()).to_bytes());
                    for (p, body) in f.iter_mut() {
                        if p.ends_with(".tar.gz") {
                            *body = tgz.clone();
                        } else if p.ends_with("SHA256SUMS") {
                            *body = sums.clone().into_bytes();
                        } else if p.ends_with(".sig") {
                            *body = sig.clone().into_bytes();
                        }
                    }
                }),
            ),
        ];
        for (why, tamper) in cases {
            let src = release("9.9.9", tamper);
            let avail = check(&src, Version(0, 1, 0)).unwrap().unwrap();
            let (dir, exe) = installed();
            let err = install(&src, &avail, &exe, &quiet())
                .unwrap_err()
                .to_string();
            assert!(err.contains(why), "{why}: {err}");
            assert_eq!(
                std::fs::read_to_string(&exe).unwrap(),
                "#!/bin/sh\necho 'ryter 0.1.0'\n",
                "{why}: the installed binary is untouched"
            );
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1, "{why}");
        }
        // A build without a release key installs nothing.
        let mut src = release("9.9.9", |_| {});
        src.key = String::new();
        let avail = check(&src, Version(0, 1, 0)).unwrap().unwrap();
        let (_dir, exe) = installed();
        assert!(
            install(&src, &avail, &exe, &quiet())
                .unwrap_err()
                .to_string()
                .contains("no release key")
        );
    }

    /// A signed release with both programs' archives (the window's only
    /// where this machine has one), served locally.
    fn release_both(version: &str, with_gui: bool) -> Source {
        let gui = format!("#!/bin/sh\necho 'ryter-gui {version}'\n");
        release_with(version, with_gui.then_some(gui.as_str()))
    }

    /// The window's archive, as the release workflow packs it: the program
    /// as `script`, its menu entry and its icon.
    fn gui_tarball(target: &str, script: &str) -> Vec<u8> {
        let dir = format!("ryter-gui-{target}");
        let entry = include_str!("../../ryter-gui/desktop/systems.zypher.ryter.desktop");
        let mut tar = tar::Builder::new(Vec::new());
        for (name, body, mode) in [
            ("ryter-gui", script.as_bytes(), 0o755),
            ("systems.zypher.ryter.desktop", entry.as_bytes(), 0o644),
            ("systems.zypher.ryter.png", &b"png"[..], 0o644),
        ] {
            let mut header = tar::Header::new_gnu();
            header.set_size(body.len() as u64);
            header.set_mode(mode);
            header.set_cksum();
            tar.append_data(&mut header, format!("{dir}/{name}"), body)
                .unwrap();
        }
        let tar = tar.into_inner().unwrap();
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gz.write_all(&tar).unwrap();
        gz.finish().unwrap()
    }

    /// A signed release of the TUI and, given its script, the window.
    fn release_with(version: &str, gui: Option<&str>) -> Source {
        let tag = format!("v{version}");
        let mut archives = Vec::new();
        for (program, name) in [(Program::Tui, "ryter"), (Program::Gui, "ryter-gui")] {
            let Some((asset, _)) = program.asset() else {
                continue;
            };
            match program {
                Program::Tui => {
                    let script = format!("#!/bin/sh\necho '{name} {version}'\n");
                    archives.push((asset, tarball_named(name, target().unwrap(), &script)));
                }
                Program::Gui => {
                    if let Some(script) = gui {
                        archives.push((asset, gui_tarball(gui_target().unwrap(), script)));
                    }
                }
            }
        }
        let sums: String = archives
            .iter()
            .map(|(a, t)| format!("{}  {a}\n", hex(&Sha256::digest(t))))
            .collect();
        let sig = b64(&signing_key().sign(sums.as_bytes()).to_bytes());
        let latest = serde_json::json!({"tag_name": tag, "html_url": "n", "draft": false, "prerelease": false});
        let mut files = vec![
            ("/latest".to_string(), latest.to_string().into_bytes()),
            (format!("/download/{tag}/SHA256SUMS"), sums.into_bytes()),
            (format!("/download/{tag}/SHA256SUMS.sig"), sig.into_bytes()),
        ];
        for (a, t) in archives {
            files.push((format!("/download/{tag}/{a}"), t));
        }
        let url = serve(files);
        Source {
            latest: format!("{url}/latest"),
            downloads: format!("{url}/download"),
            key: b64(signing_key().verifying_key().as_bytes()),
        }
    }

    fn version_of(exe: &Path) -> String {
        let out = std::process::Command::new(exe)
            .arg("--version")
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// Both programs installed side by side: updating either updates both,
    /// each from its own archive. The window is never given the TUI.
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[test]
    fn both_programs_update_together() {
        use std::os::unix::fs::PermissionsExt;
        for start in ["ryter", "ryter-gui"] {
            let src = release_both("9.9.9", true);
            let avail = check(&src, Version(0, 1, 0)).unwrap().unwrap();
            let dir = TempDir::new().unwrap();
            for name in ["ryter", "ryter-gui"] {
                let p = dir.path().join(name);
                std::fs::write(&p, format!("#!/bin/sh\necho '{name} 0.1.0'\n")).unwrap();
                std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
            let also = install(&src, &avail, &dir.path().join(start), &quiet()).unwrap();
            assert!(
                also.unwrap().contains("9.9.9 is installed beside it"),
                "{start}"
            );
            assert_eq!(
                version_of(&dir.path().join("ryter")),
                "ryter 9.9.9",
                "{start}"
            );
            assert_eq!(
                version_of(&dir.path().join("ryter-gui")),
                "ryter-gui 9.9.9",
                "{start}"
            );
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2, "{start}");
        }
    }

    /// The TUI alone updates alone; a release without the window's archive
    /// still updates the TUI and leaves the window as it was, saying so.
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[test]
    fn a_missing_window_archive_leaves_the_window_alone() {
        use std::os::unix::fs::PermissionsExt;
        let src = release_both("9.9.9", true);
        let avail = check(&src, Version(0, 1, 0)).unwrap().unwrap();
        let (_dir, exe) = installed();
        assert_eq!(install(&src, &avail, &exe, &quiet()).unwrap(), None);
        assert_eq!(version_of(&exe), "ryter 9.9.9");

        let src = release_both("9.9.9", false);
        let avail = check(&src, Version(0, 1, 0)).unwrap().unwrap();
        let dir = TempDir::new().unwrap();
        for name in ["ryter", "ryter-gui"] {
            let p = dir.path().join(name);
            std::fs::write(&p, format!("#!/bin/sh\necho '{name} 0.1.0'\n")).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let also = install(&src, &avail, &dir.path().join("ryter"), &quiet()).unwrap();
        assert!(also.unwrap().contains("stays as it was"));
        assert_eq!(version_of(&dir.path().join("ryter")), "ryter 9.9.9");
        assert_eq!(version_of(&dir.path().join("ryter-gui")), "ryter-gui 0.1.0");
        // Started from the window, with no archive for it: nothing changes.
        let err = install(&src, &avail, &dir.path().join("ryter-gui"), &quiet())
            .unwrap_err()
            .to_string();
        assert!(err.contains("no prebuilt window"), "{err}");
        assert_eq!(version_of(&dir.path().join("ryter-gui")), "ryter-gui 0.1.0");
    }

    /// A window that can't start here (its libraries missing, as on a server)
    /// isn't updated, and no update says it failed.
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[test]
    fn a_companion_that_cannot_run_is_left_alone() {
        use std::os::unix::fs::PermissionsExt;
        let src = release_both("9.9.9", true);
        let avail = check(&src, Version(0, 1, 0)).unwrap().unwrap();
        let (dir, exe) = installed();
        let gui = dir.path().join("ryter-gui");
        // Like a missing shared library: the loader isn't there.
        std::fs::write(
            &gui,
            "#!/nonexistent/loader
",
        )
        .unwrap();
        std::fs::set_permissions(&gui, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(install(&src, &avail, &exe, &quiet()).unwrap(), None);
        assert_eq!(version_of(&exe), "ryter 9.9.9");
        assert_eq!(
            std::fs::read_to_string(&gui).unwrap(),
            "#!/nonexistent/loader\n"
        );
    }

    /// A link beside the program is someone else's install: left alone.
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[test]
    fn a_linked_companion_is_left_alone() {
        let src = release_both("9.9.9", true);
        let avail = check(&src, Version(0, 1, 0)).unwrap().unwrap();
        let (dir, exe) = installed();
        let elsewhere = TempDir::new().unwrap();
        let real = elsewhere.path().join("ryter-gui");
        std::fs::write(&real, "keep").unwrap();
        std::os::unix::fs::symlink(&real, dir.path().join("ryter-gui")).unwrap();
        assert_eq!(install(&src, &avail, &exe, &quiet()).unwrap(), None);
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "keep");
    }

    /// Drafts and pre-releases are never offered.
    #[test]
    fn drafts_and_prereleases_are_not_offered() {
        for (key, tag) in [
            ("draft", "v9.9.9"),
            ("prerelease", "v9.9.9"),
            ("none", "v9.9.9-rc1"),
        ] {
            // GitHub's shape and codevault's.
            for name in ["tag_name", "tag"] {
                let src = release("9.9.9", move |f| {
                    let mut latest = serde_json::json!({ name: tag, "html_url": "x" });
                    if key != "none" {
                        latest[key] = serde_json::json!(true);
                    }
                    f[0].1 = latest.to_string().into_bytes();
                });
                assert_eq!(check(&src, Version(0, 1, 0)).unwrap(), None, "{key} {name}");
            }
        }
    }

    /// codevault's latest release names its tag `tag` and has no page link;
    /// the page is the release's on codevault.
    #[test]
    fn a_release_in_codevaults_shape_is_offered() {
        let src = release("9.9.9", |f| {
            f[0].1 = serde_json::json!({"id": 7, "tag": "v9.9.9", "title": "Ryter 9.9.9", "draft": false, "prerelease": false, "latest": true, "assets": []})
                .to_string()
                .into_bytes();
        });
        let avail = check(&src, Version(0, 1, 0)).unwrap().unwrap();
        assert_eq!(avail.tag, "v9.9.9");
        assert_eq!(avail.version, Version(9, 9, 9));
        assert_eq!(
            avail.notes,
            "https://codevault.sh/zypher-systems/Ryter/releases/tag/v9.9.9"
        );
        let (_dir, exe) = installed();
        install(&src, &avail, &exe, &quiet()).unwrap();
    }

    /// A development build and a cargo install aren't Ryter's to replace.
    #[test]
    fn only_an_installed_release_is_replaced() {
        for dev in [
            "/home/me/ryter/target/release/ryter",
            "/home/me/ryter/target/debug/ryter",
            "/home/me/ryter/target/x86_64-unknown-linux-musl/release/ryter",
        ] {
            let err = replaceable(Path::new(dev), None, true)
                .unwrap_err()
                .to_string();
            assert!(err.contains("development build"), "{dev}: {err}");
        }
        let cargo = Path::new("/home/me/.cargo/bin");
        let err = replaceable(&cargo.join("ryter"), Some(cargo), true)
            .unwrap_err()
            .to_string();
        assert!(err.contains("cargo install"), "{err}");
        let installed = Path::new("/home/me/.local/bin/ryter");
        assert!(replaceable(installed, Some(cargo), true).is_ok());
        // Only a binary the release workflow built replaces itself: a cargo
        // build in a target folder of any name doesn't. One in
        // `target-updtest/` was replaced in a live test.
        let err = replaceable(Path::new("/x/target-updtest/release/ryter"), None, false)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("built with cargo") && err.contains("install.sh"),
            "{err}"
        );
        assert!(replaceable(installed, Some(cargo), false).is_err());
    }

    /// A folder Ryter can't write to says how to update instead.
    #[cfg(unix)]
    #[test]
    fn a_folder_it_cant_write_says_how_to_update() {
        use std::os::unix::fs::PermissionsExt;
        let (dir, exe) = installed();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o555)).unwrap();
        let probe = dir.path().join("probe");
        if std::fs::write(&probe, "x").is_ok() {
            // Running as root: permissions don't apply, so there's nothing to see.
            let _ = std::fs::remove_file(probe);
        } else {
            let err = replace_within(&exe, b"#!/bin/sh\n", Version(9, 9, 9), PROBE_LIMIT)
                .unwrap_err()
                .to_string();
            assert!(
                err.contains("can't write to") && err.contains("install.sh"),
                "{err}"
            );
        }
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// A signed 9.9.9 release whose binary is `script`.
    fn signed_script(script: &'static str) -> Source {
        release("9.9.9", move |f| {
            let target = target().unwrap();
            let tgz = tarball_of(target, script);
            let sums = format!("{}  ryter-{target}.tar.gz\n", hex(&Sha256::digest(&tgz)));
            let sig = b64(&signing_key().sign(sums.as_bytes()).to_bytes());
            for (p, body) in f.iter_mut() {
                if p.ends_with(".tar.gz") {
                    *body = tgz.clone();
                } else if p.ends_with("SHA256SUMS") {
                    *body = sums.clone().into_bytes();
                } else if p.ends_with(".sig") {
                    *body = sig.clone().into_bytes();
                }
            }
        })
    }

    /// A signed binary that hangs, or floods its output, when asked its
    /// version can't hold the update up: a timely error, the installed
    /// binary untouched, and no update file left behind. One whose child
    /// holds its output open after it answers installs at once. The probe
    /// used to wait for ever (a reviewer's signed `sleep 30`).
    #[test]
    fn a_binary_that_hangs_cant_hold_the_update_up() {
        let limit = Duration::from_secs(1);
        for (why, script) in [
            ("hangs", "#!/bin/sh\nsleep 30 & sleep 30\n"),
            (
                "floods",
                "#!/bin/sh\nwhile :; do echo 'ryter 9.9.9 and more'; done\n",
            ),
        ] {
            let src = signed_script(script);
            let avail = check(&src, Version(0, 1, 0)).unwrap().unwrap();
            let (dir, exe) = installed();
            let started = Instant::now();
            let err = install_within(&src, &avail, &exe, &quiet(), limit)
                .unwrap_err()
                .to_string();
            assert!(
                started.elapsed() < Duration::from_secs(5),
                "{why}: took {:?}",
                started.elapsed()
            );
            assert!(err.contains("nothing was installed"), "{why}: {err}");
            assert_eq!(
                std::fs::read_to_string(&exe).unwrap(),
                "#!/bin/sh\necho 'ryter 0.1.0'\n",
                "{why}: the installed binary is untouched"
            );
            let left: Vec<_> = std::fs::read_dir(dir.path())
                .unwrap()
                .flatten()
                .map(|e| e.file_name())
                .collect();
            assert_eq!(left.len(), 1, "{why}: {left:?}");
        }
        let src = signed_script("#!/bin/sh\nsleep 3 &\necho 'ryter 9.9.9'\n");
        let avail = check(&src, Version(0, 1, 0)).unwrap().unwrap();
        let (_dir, exe) = installed();
        let started = Instant::now();
        install_within(&src, &avail, &exe, &quiet(), limit).unwrap();
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "took {:?}",
            started.elapsed()
        );
        assert!(std::fs::read_to_string(&exe).unwrap().contains("sleep 3"));
    }

    /// An update file an interrupted update left behind goes once it's an
    /// hour old; a newer one may be another Ryter's, at work.
    #[test]
    fn leftovers_of_an_interrupted_update_are_cleared() {
        let (dir, exe) = installed();
        let old = dir.path().join(".ryter.update-1");
        let new = dir.path().join(".ryter.update-2");
        std::fs::write(&old, "x").unwrap();
        std::fs::write(&new, "x").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&old)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - Duration::from_secs(2 * 60 * 60))
            .unwrap();
        clear_leftovers(dir.path());
        assert!(!old.exists() && new.exists() && exe.exists());
    }

    /// At launch: install mode installs and says to restart, notify mode
    /// only says it's out, a failed install says why, and it all happens at
    /// most once a day. Offline, it says nothing and tries next launch.
    #[test]
    fn the_launch_check_installs_or_notifies() {
        let src = release("9.9.9", |_| {});
        let old = Version(0, 1, 0);
        let (_dir, exe) = installed();
        let at = |p: &Path| {
            let p = p.to_path_buf();
            move || Ok(p)
        };

        let home = TempDir::new().unwrap();
        let said = launch(
            home.path(),
            UpdateMode::Notify,
            &quiet(),
            &src,
            old,
            at(&exe),
            100,
            true,
        )
        .unwrap();
        assert!(
            said.contains("9.9.9 is out (you have 0.1.0). `ryter update` installs it"),
            "{said}"
        );
        assert!(
            std::fs::read_to_string(&exe).unwrap().contains("0.1.0"),
            "notify installs nothing"
        );
        assert_eq!(
            launch(
                home.path(),
                UpdateMode::Install,
                &quiet(),
                &src,
                old,
                at(&exe),
                200,
                true
            ),
            None
        );

        let home = TempDir::new().unwrap();
        let said = launch(
            home.path(),
            UpdateMode::Install,
            &quiet(),
            &src,
            old,
            at(&exe),
            100,
            true,
        )
        .unwrap();
        assert!(
            said.starts_with("Ryter 9.9.9 is installed. Restart Ryter to use it."),
            "{said}"
        );
        let out = std::process::Command::new(&exe)
            .arg("--version")
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "ryter 9.9.9");

        let home = TempDir::new().unwrap();
        let refused = || Err(Error::Config("built with cargo".into()));
        let said = launch(
            home.path(),
            UpdateMode::Install,
            &quiet(),
            &src,
            old,
            refused,
            100,
            true,
        )
        .unwrap();
        assert!(
            said.contains("couldn't be installed") && said.contains("built with cargo"),
            "{said}"
        );

        // A cargo build copied anywhere is told how to update, not that
        // `ryter update` installs it, and nothing is downloaded or replaced.
        let home = TempDir::new().unwrap();
        let before = std::fs::read(&exe).unwrap();
        let said = launch(
            home.path(),
            UpdateMode::Install,
            &quiet(),
            &src,
            old,
            at(&exe),
            100,
            false,
        )
        .unwrap();
        assert!(
            said.contains("built with cargo") && !said.contains("`ryter update` installs"),
            "{said}"
        );
        assert_eq!(std::fs::read(&exe).unwrap(), before, "untouched");

        let home = TempDir::new().unwrap();
        let mut offline = src.clone();
        offline.latest = "http://127.0.0.1:1/latest".into();
        assert_eq!(
            launch(
                home.path(),
                UpdateMode::Install,
                &quiet(),
                &offline,
                old,
                at(&exe),
                100,
                true
            ),
            None
        );
        assert!(due(home.path(), 101), "tried again next launch");
    }

    /// The launch check runs at most once a day.
    #[test]
    fn the_launch_check_is_daily() {
        let home = TempDir::new().unwrap();
        assert!(due(home.path(), 1_000_000));
        record(home.path(), 1_000_000);
        assert!(!due(home.path(), 1_000_000 + 3600));
        assert!(due(home.path(), 1_000_000 + CHECK_EVERY_SECS));
        assert_eq!(
            on_launch(home.path(), UpdateMode::Off, WindowChoice::Auto),
            None
        );
    }

    /// A machine with a desktop, writing the menu entry under `data`.
    fn desktop(data: &Path, window: WindowChoice) -> Machine {
        Machine {
            window,
            adds_window: true,
            desktop: true,
            data: Some(data.to_path_buf()),
            caches: false,
        }
    }

    fn entry_in(data: &Path) -> PathBuf {
        data.join("applications/systems.zypher.ryter.desktop")
    }

    fn icon_in(data: &Path) -> PathBuf {
        data.join("icons/hicolor/256x256/apps/systems.zypher.ryter.png")
    }

    #[cfg(unix)]
    fn mode_of(p: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(p).unwrap().permissions().mode() & 0o777
    }

    /// The TUI updating with no window beside it, on a desktop, adds the
    /// window: run once first, then put in place, with its menu entry
    /// running it by its full path and its icon. The window never adds a
    /// missing TUI.
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[test]
    fn a_tui_update_adds_the_window_on_a_desktop() {
        let src = release_both("9.9.9", true);
        let avail = check(&src, Version(0, 1, 0)).unwrap().unwrap();
        let (dir, exe) = installed();
        let data = TempDir::new().unwrap();
        let machine = desktop(data.path(), WindowChoice::Auto);
        let also = install(&src, &avail, &exe, &machine).unwrap().unwrap();
        assert_eq!(
            also,
            "ryter-gui 9.9.9 is added beside it, with Ryter in your applications menu"
        );
        assert_eq!(version_of(&exe), "ryter 9.9.9");
        let gui = dir.path().join("ryter-gui");
        assert_eq!(version_of(&gui), "ryter-gui 9.9.9");
        assert_eq!(mode_of(&gui), 0o755);
        let entry = std::fs::read_to_string(entry_in(data.path())).unwrap();
        assert!(
            entry.contains(&format!("\nExec=\"{}\" %f\n", gui.display())),
            "{entry}"
        );
        assert!(entry.contains("\nIcon=systems.zypher.ryter\n"), "{entry}");
        assert_eq!(std::fs::read(icon_in(data.path())).unwrap(), b"png");
        assert_eq!(mode_of(&entry_in(data.path())), 0o644);
        assert_eq!(mode_of(&icon_in(data.path())), 0o644);
        let mut left: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(left, ["ryter", "ryter-gui"], "no update file left behind");
        let apps: Vec<_> = std::fs::read_dir(data.path().join("applications"))
            .unwrap()
            .flatten()
            .collect();
        assert_eq!(apps.len(), 1, "no staging file left behind");

        // The window updating itself, with no TUI beside it, adds no TUI.
        let src = release_both("9.9.10", true);
        let avail = check(&src, Version(0, 1, 0)).unwrap().unwrap();
        std::fs::remove_file(&exe).unwrap();
        assert_eq!(install(&src, &avail, &gui, &machine).unwrap(), None);
        assert_eq!(version_of(&gui), "ryter-gui 9.9.10");
        assert!(!exe.exists());
    }

    /// `never`, no desktop, or a release without the window: the TUI
    /// updates alone and nothing is written for a window.
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[test]
    fn the_window_is_added_only_when_it_should_be() {
        for (case, with_gui, mut machine) in [
            ("never", true, WindowChoice::Never),
            ("no desktop", true, WindowChoice::Auto),
            ("no window in the release", false, WindowChoice::Auto),
        ]
        .map(|(case, with_gui, window)| (case, with_gui, quiet_with(window)))
        {
            let data = TempDir::new().unwrap();
            machine.data = Some(data.path().to_path_buf());
            machine.desktop = case != "no desktop";
            let src = release_both("9.9.9", with_gui);
            let avail = check(&src, Version(0, 1, 0)).unwrap().unwrap();
            let (dir, exe) = installed();
            assert_eq!(
                install(&src, &avail, &exe, &machine).unwrap(),
                None,
                "{case}"
            );
            assert_eq!(version_of(&exe), "ryter 9.9.9", "{case}");
            assert!(!dir.path().join("ryter-gui").exists(), "{case}");
            assert_eq!(std::fs::read_dir(data.path()).unwrap().count(), 0, "{case}");
        }
    }

    fn quiet_with(window: WindowChoice) -> Machine {
        Machine { window, ..quiet() }
    }

    /// A window that can't start here (WebKitGTK missing) isn't added:
    /// nothing is left behind, the TUI is still updated, and it says why.
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[test]
    fn a_window_that_cannot_start_is_not_added() {
        let src = release_with("9.9.9", Some("#!/nonexistent/loader\n"));
        let avail = check(&src, Version(0, 1, 0)).unwrap().unwrap();
        let (dir, exe) = installed();
        let data = TempDir::new().unwrap();
        let also = install(
            &src,
            &avail,
            &exe,
            &desktop(data.path(), WindowChoice::Auto),
        )
        .unwrap()
        .unwrap();
        assert!(
            also.starts_with("the window wasn't added: it didn't start here"),
            "{also}"
        );
        assert!(also.contains("WebKitGTK 4.1"), "{also}");
        assert!(also.contains("RYTER_GUI=1"), "{also}");
        assert_eq!(version_of(&exe), "ryter 9.9.9");
        assert_eq!(
            std::fs::read_dir(dir.path()).unwrap().count(),
            1,
            "only ryter"
        );
        assert_eq!(
            std::fs::read_dir(data.path()).unwrap().count(),
            0,
            "no entry"
        );
    }

    /// A window that runs but isn't the release it says (a packaging slip)
    /// isn't added either, and the reason given is that, not WebKitGTK.
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[test]
    fn a_window_that_isnt_its_release_is_not_blamed_on_webkit() {
        let src = release_with("9.9.9", Some("#!/bin/sh\necho 'ryter-gui 9.9.8'\n"));
        let avail = check(&src, Version(0, 1, 0)).unwrap().unwrap();
        let (dir, exe) = installed();
        let data = TempDir::new().unwrap();
        let also = install(
            &src,
            &avail,
            &exe,
            &desktop(data.path(), WindowChoice::Auto),
        )
        .unwrap()
        .unwrap();
        assert!(also.starts_with("the window wasn't added: "), "{also}");
        assert!(also.contains("not version 9.9.9"), "{also}");
        assert!(!also.contains("WebKitGTK"), "{also}");
        assert!(!also.contains("didn't start here"), "{also}");
        assert_eq!(version_of(&exe), "ryter 9.9.9");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    /// Only a binary that didn't run is told apart: a failed write, or a
    /// wrong version, is something else.
    #[test]
    fn staging_says_whether_the_binary_ran() {
        let (dir, exe) = installed();
        let limit = Duration::from_secs(5);
        let ran = |binary: &[u8]| {
            stage_checked(dir.path(), binary, Version(9, 9, 9), limit, &exe).map(|tmp| {
                let _ = std::fs::remove_file(tmp);
            })
        };
        assert!(ran(b"#!/bin/sh\necho 'ryter 9.9.9'\n").is_ok());
        assert!(matches!(
            ran(b"#!/nonexistent/loader\n"),
            Err(Staging::DidntRun(_))
        ));
        assert!(matches!(
            ran(b"#!/bin/sh\nexit 3\n"),
            Err(Staging::DidntRun(_))
        ));
        assert!(matches!(
            ran(b"#!/bin/sh\necho 'ryter 1.0.0'\n"),
            Err(Staging::Other(_))
        ));
        let gone = dir.path().join("gone");
        assert!(matches!(
            stage_checked(&gone, b"x", Version(9, 9, 9), limit, &exe),
            Err(Staging::Other(_))
        ));
        assert_eq!(
            std::fs::read_dir(dir.path()).unwrap().count(),
            1,
            "nothing left"
        );
    }

    /// Each staging file has its own name, even within one process.
    #[test]
    fn every_staging_name_is_new() {
        let a = staging_name("ryter");
        let b = staging_name("ryter");
        assert_ne!(a, b);
        assert!(a.starts_with(&format!(".ryter.update-{}-", std::process::id())));
        assert!(a.ends_with("-ryter"), "{a}");
    }

    /// The launch check's install and `/update` run in one process: two
    /// installs at once each stage their own file, one after the other,
    /// and both succeed with the new binary in place and nothing left over.
    #[test]
    fn two_installs_at_once_dont_collide() {
        let src = signed_script("#!/bin/sh\nsleep 0.2\necho 'ryter 9.9.9'\n");
        let avail = check(&src, Version(0, 1, 0)).unwrap().unwrap();
        let (dir, exe) = installed();
        let results: Vec<_> = std::thread::scope(|s| {
            let runs: Vec<_> = (0..2)
                .map(|_| s.spawn(|| install(&src, &avail, &exe, &quiet())))
                .collect();
            runs.into_iter().map(|r| r.join().unwrap()).collect()
        });
        for r in &results {
            assert!(r.is_ok(), "{r:?}");
        }
        assert_eq!(version_of(&exe), "ryter 9.9.9");
        assert_eq!(
            std::fs::read_dir(dir.path()).unwrap().count(),
            1,
            "only ryter"
        );
    }

    /// A folder with a `'` in it is still one word in the command to paste.
    #[test]
    fn the_install_command_quotes_its_folder() {
        let dir = Path::new("/home/o'neil/.local/bin");
        assert_eq!(sh_quoted(dir), r"'/home/o'\''neil/.local/bin'");
        assert!(install_into(dir).contains(r"RYTER_INSTALL_DIR='/home/o'\''neil/.local/bin' sh"));
        assert!(
            install_with_window(dir)
                .contains(r"RYTER_GUI=1 RYTER_INSTALL_DIR='/home/o'\''neil/.local/bin' sh")
        );
        // What a shell makes of it.
        let out = std::process::Command::new("sh")
            .arg("-c")
            .arg(format!("printf %s {}", sh_quoted(dir)))
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            "/home/o'neil/.local/bin"
        );
    }

    /// A window already beside the TUI is updated whatever the setting,
    /// and its menu entry is written again; the window updating itself
    /// writes it too. A link beside the TUI is left alone, and gets no entry.
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[test]
    fn an_installed_window_is_updated_with_its_entry() {
        use std::os::unix::fs::PermissionsExt;
        for start in ["ryter", "ryter-gui"] {
            let src = release_both("9.9.9", true);
            let avail = check(&src, Version(0, 1, 0)).unwrap().unwrap();
            let dir = TempDir::new().unwrap();
            for name in ["ryter", "ryter-gui"] {
                let p = dir.path().join(name);
                std::fs::write(&p, format!("#!/bin/sh\necho '{name} 0.1.0'\n")).unwrap();
                std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
            let data = TempDir::new().unwrap();
            std::fs::create_dir_all(data.path().join("applications")).unwrap();
            std::fs::write(entry_in(data.path()), "Exec=old\n").unwrap();
            let machine = desktop(data.path(), WindowChoice::Never);
            let also = install(&src, &avail, &dir.path().join(start), &machine)
                .unwrap()
                .unwrap();
            assert!(
                also.contains("9.9.9 is installed beside it"),
                "{start}: {also}"
            );
            assert_eq!(version_of(&dir.path().join("ryter-gui")), "ryter-gui 9.9.9");
            let entry = std::fs::read_to_string(entry_in(data.path())).unwrap();
            assert!(
                entry.contains(&format!(
                    "Exec=\"{}\" %f",
                    dir.path().join("ryter-gui").display()
                )),
                "{start}: {entry}"
            );
            assert!(icon_in(data.path()).is_file(), "{start}");
        }

        let src = release_both("9.9.9", true);
        let avail = check(&src, Version(0, 1, 0)).unwrap().unwrap();
        let (dir, exe) = installed();
        let elsewhere = TempDir::new().unwrap();
        let real = elsewhere.path().join("ryter-gui");
        std::fs::write(&real, "keep").unwrap();
        std::os::unix::fs::symlink(&real, dir.path().join("ryter-gui")).unwrap();
        let data = TempDir::new().unwrap();
        let machine = desktop(data.path(), WindowChoice::Auto);
        assert_eq!(install(&src, &avail, &exe, &machine).unwrap(), None);
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "keep");
        assert!(dir.path().join("ryter-gui").is_symlink());
        assert_eq!(std::fs::read_dir(data.path()).unwrap().count(), 0);
    }

    /// A folder whose name a menu entry can't carry gets the window but no
    /// entry, and says so.
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[test]
    fn an_odd_folder_gets_no_menu_entry() {
        let src = release_both("9.9.9", true);
        let avail = check(&src, Version(0, 1, 0)).unwrap().unwrap();
        let root = TempDir::new().unwrap();
        let dir = root.path().join("a$b");
        std::fs::create_dir(&dir).unwrap();
        let exe = dir.join("ryter");
        std::fs::write(&exe, "#!/bin/sh\necho 'ryter 0.1.0'\n").unwrap();
        let data = TempDir::new().unwrap();
        let also = install(
            &src,
            &avail,
            &exe,
            &desktop(data.path(), WindowChoice::Auto),
        )
        .unwrap()
        .unwrap();
        assert!(
            also.contains("ryter-gui 9.9.9 is added beside it; no menu entry"),
            "{also}"
        );
        assert_eq!(version_of(&dir.join("ryter-gui")), "ryter-gui 9.9.9");
        assert!(!entry_in(data.path()).exists());
    }

    /// Update now: the latest release says so, a cargo build is told how to
    /// update, and a release build installs and says to restart.
    #[test]
    fn update_now_says_what_it_did() {
        let src = release("9.9.9", |_| {});
        let (_dir, exe) = installed();
        let at = |p: &Path| {
            let p = p.to_path_buf();
            move || Ok(p)
        };
        assert_eq!(
            now_with(&src, Version(9, 9, 9), at(&exe), true, &quiet()).unwrap(),
            "Ryter 9.9.9 is the latest release"
        );
        let err = now_with(&src, Version(0, 1, 0), at(&exe), false, &quiet())
            .unwrap_err()
            .to_string();
        assert!(err.contains("built with cargo"), "{err}");
        assert!(std::fs::read_to_string(&exe).unwrap().contains("0.1.0"));
        let said = now_with(&src, Version(0, 1, 0), at(&exe), true, &quiet()).unwrap();
        assert!(
            said.starts_with("Ryter 9.9.9 is installed. Restart Ryter to use it."),
            "{said}"
        );
        assert_eq!(version_of(&exe), "ryter 9.9.9");
    }

    /// The launch check, as `on_launch` describes this machine: a desktop,
    /// `window`, and no window added by itself.
    fn at_launch(data: &Path, window: WindowChoice) -> Machine {
        Machine {
            adds_window: false,
            ..desktop(data, window)
        }
    }

    /// At launch, a missing window isn't added, even with `auto` on a
    /// desktop and a release that has it: the TUI is updated, and the
    /// message says once how to add the window and how to stop the offer.
    /// The next launch check doesn't say it again.
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[test]
    fn the_launch_check_offers_a_missing_window_once() {
        let home = TempDir::new().unwrap();
        let data = TempDir::new().unwrap();
        let (dir, exe) = installed();
        let at = |p: &Path| {
            let p = p.to_path_buf();
            move || Ok(p)
        };
        let machine = at_launch(data.path(), WindowChoice::Auto);
        let src = release_both("9.9.9", true);
        let said = launch(
            home.path(),
            UpdateMode::Install,
            &machine,
            &src,
            Version(0, 1, 0),
            at(&exe),
            100,
            true,
        )
        .unwrap();
        assert!(
            said.starts_with("Ryter 9.9.9 is installed. Restart Ryter to use it."),
            "{said}"
        );
        assert!(said.ends_with(WINDOW_OFFER), "{said}");
        assert!(WINDOW_OFFER.contains("`ryter update`"));
        assert!(WINDOW_OFFER.contains("/update"));
        assert!(WINDOW_OFFER.contains("Update now"));
        assert!(WINDOW_OFFER.contains("Add the window to never in /settings"));
        assert!(WINDOW_OFFER.contains("Settings → Updates"));
        assert_eq!(version_of(&exe), "ryter 9.9.9");
        assert!(!dir.path().join("ryter-gui").exists(), "not added");
        assert_eq!(std::fs::read_dir(data.path()).unwrap().count(), 0);

        // A day later, the next release: updated again, not offered again.
        let src = release_both("9.9.10", true);
        let said = launch(
            home.path(),
            UpdateMode::Install,
            &machine,
            &src,
            Version(9, 9, 9),
            at(&exe),
            100 + CHECK_EVERY_SECS,
            true,
        )
        .unwrap();
        assert!(said.starts_with("Ryter 9.9.10 is installed."), "{said}");
        assert!(!said.contains(WINDOW_OFFER), "said once: {said}");
        assert!(!dir.path().join("ryter-gui").exists(), "still not added");
        let state = state(home.path());
        assert_eq!(state["window_offered"], true);
        assert_eq!(state["checked"], 100 + CHECK_EVERY_SECS);
    }

    /// At launch, a window already beside the TUI is still updated with it,
    /// and nothing is offered.
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[test]
    fn the_launch_check_updates_an_installed_window() {
        use std::os::unix::fs::PermissionsExt;
        let home = TempDir::new().unwrap();
        let data = TempDir::new().unwrap();
        let dir = TempDir::new().unwrap();
        for name in ["ryter", "ryter-gui"] {
            let p = dir.path().join(name);
            std::fs::write(&p, format!("#!/bin/sh\necho '{name} 0.1.0'\n")).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let exe = dir.path().join("ryter");
        let src = release_both("9.9.9", true);
        let said = launch(
            home.path(),
            UpdateMode::Install,
            &at_launch(data.path(), WindowChoice::Auto),
            &src,
            Version(0, 1, 0),
            move || Ok(exe),
            100,
            true,
        )
        .unwrap();
        assert!(
            said.contains("ryter-gui 9.9.9 is installed beside it"),
            "{said}"
        );
        assert!(!said.contains(WINDOW_OFFER), "{said}");
        assert_eq!(version_of(&dir.path().join("ryter-gui")), "ryter-gui 9.9.9");
        assert!(entry_in(data.path()).is_file());
        assert_ne!(state(home.path())["window_offered"], true);
    }

    /// An update asked for (`ryter update`, `/update`, Update now) with
    /// `auto` adds the missing window: with a newer release, and with none,
    /// from the release this TUI is.
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[test]
    fn an_update_asked_for_adds_the_window() {
        let at = |p: &Path| {
            let p = p.to_path_buf();
            move || Ok(p)
        };
        let src = release_both("9.9.9", true);
        let data = TempDir::new().unwrap();
        let machine = desktop(data.path(), WindowChoice::Auto);
        let (dir, exe) = installed();
        let said = now_with(&src, Version(0, 1, 0), at(&exe), true, &machine).unwrap();
        assert!(
            said.starts_with(
                "Ryter 9.9.9 is installed (ryter-gui 9.9.9 is added beside it, with Ryter in \
                 your applications menu)"
            ),
            "{said}"
        );
        assert_eq!(version_of(&dir.path().join("ryter-gui")), "ryter-gui 9.9.9");

        // Already the latest (the launch check updated it): the window is
        // still added, from this release.
        let data = TempDir::new().unwrap();
        let machine = desktop(data.path(), WindowChoice::Auto);
        let (dir, exe) = installed();
        let said = now_with(&src, Version(9, 9, 9), at(&exe), true, &machine).unwrap();
        assert_eq!(
            said,
            "Ryter 9.9.9 is the latest release (ryter-gui 9.9.9 is added beside it, with Ryter \
             in your applications menu)"
        );
        assert_eq!(version_of(&dir.path().join("ryter-gui")), "ryter-gui 9.9.9");
        assert!(entry_in(data.path()).is_file());
        assert!(
            std::fs::read_to_string(&exe).unwrap().contains("0.1.0"),
            "the TUI isn't touched"
        );

        // A cargo build, or a release without the window: nothing added.
        for (release_build, with_gui) in [(false, true), (true, false)] {
            let src = release_both("9.9.9", with_gui);
            let (dir, exe) = installed();
            let said = now_with(&src, Version(9, 9, 9), at(&exe), release_build, &machine).unwrap();
            assert_eq!(said, "Ryter 9.9.9 is the latest release");
            assert!(!dir.path().join("ryter-gui").exists());
        }
    }

    /// `never`: the launch check says nothing about the window and adds
    /// none, and neither does an update asked for.
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[test]
    fn never_says_nothing_about_the_window() {
        let at = |p: &Path| {
            let p = p.to_path_buf();
            move || Ok(p)
        };
        let home = TempDir::new().unwrap();
        let data = TempDir::new().unwrap();
        let src = release_both("9.9.9", true);
        let (dir, exe) = installed();
        let said = launch(
            home.path(),
            UpdateMode::Install,
            &at_launch(data.path(), WindowChoice::Never),
            &src,
            Version(0, 1, 0),
            at(&exe),
            100,
            true,
        )
        .unwrap();
        assert!(said.starts_with("Ryter 9.9.9 is installed."), "{said}");
        assert!(!said.contains("ryter-gui"), "{said}");
        assert!(!dir.path().join("ryter-gui").exists());
        assert_ne!(state(home.path())["window_offered"], true);

        let machine = desktop(data.path(), WindowChoice::Never);
        let (dir, exe) = installed();
        let said = now_with(&src, Version(0, 1, 0), at(&exe), true, &machine).unwrap();
        assert!(!said.contains("ryter-gui"), "{said}");
        let said = now_with(&src, Version(9, 9, 9), at(&exe), true, &machine).unwrap();
        assert_eq!(said, "Ryter 9.9.9 is the latest release");
        assert!(!dir.path().join("ryter-gui").exists());
        assert_eq!(std::fs::read_dir(data.path()).unwrap().count(), 0);
    }

    /// The launch check's file keeps what it holds: recording a check
    /// keeps the offer said, and a file that isn't an object is replaced.
    #[test]
    fn the_launch_state_keeps_the_offer() {
        let home = TempDir::new().unwrap();
        assert_eq!(window_offer(home.path()), Some(WINDOW_OFFER));
        record(home.path(), 5);
        assert_eq!(window_offer(home.path()), None);
        assert!(!due(home.path(), 6));
        std::fs::write(home.path().join("update.json"), "[1]").unwrap();
        record(home.path(), 7);
        assert_eq!(state(home.path())["checked"], 7);
    }
}
