//! Landlock profiles. Off by default; a requested profile fail-closes if the kernel cannot enforce it.
//!
//! What a sandboxed tool thread can reach, besides the project:
//!
//! - **System folders,** to read and run: `/usr`, `/bin`, `/etc`, and the
//!   places package managers install to (`/opt`, `/nix`, `/snap`, Homebrew).
//! - **A few devices,** to read and write: `/dev/null` and its kin. `git`
//!   opens `/dev/null` for writing before it does anything, and every
//!   `> /dev/null` in a script does the same.
//! - **The user's tools,** to read and run: toolchains installed under the
//!   home folder (`~/.cargo/bin`, `~/.rustup`, node managers) and whatever
//!   else is on `PATH` there. Without them most projects can't build.
//! - **The tools' download caches,** to write: a build that fetches a
//!   dependency writes it there.
//! - **Part of Ryter's own folder:** the active session's notes and pages
//!   to write; its saved tool outputs (`out/`), skills and the rules file
//!   to read. Records stay outside tools.
//!
//! - **Scratch space,** to read and write: `/tmp` and `/var/tmp`. Tools and
//!   scripts name `/tmp` outright, and with it shut they failed with
//!   "Permission denied".
//!
//! Never the rest of the home folder, `~/.ssh`, the tools' saved logins
//! (`~/.cargo/credentials.toml`, `~/.npmrc`), or Ryter's keys.
//! Landlock has no "all but this" rule, so each is a list of what is
//! granted, never a parent with exceptions.
//!
//! The sandbox is the filesystem only. It doesn't limit the network, and a
//! command that can reach the Docker socket can reach the whole machine.

use std::path::{Path, PathBuf};
use std::str::FromStr;

use crate::error::{Error, Result};

/// Filesystem sandbox profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SandboxProfile {
    /// No Landlock. Default.
    Off,
    /// Workspace and active notes/pages writable, with a small shared read set.
    Workspace,
    /// Like [`Self::Workspace`] but the project tree is read-only.
    ReadOnly,
}

impl SandboxProfile {
    /// Config / flag spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Workspace => "workspace",
            Self::ReadOnly => "read-only",
        }
    }
}

impl std::fmt::Display for SandboxProfile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for SandboxProfile {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "off" | "none" | "false" => Ok(Self::Off),
            "workspace" | "ws" => Ok(Self::Workspace),
            "read-only" | "readonly" | "ro" => Ok(Self::ReadOnly),
            other => Err(Error::Config(format!(
                "unknown sandbox {other:?} (off|workspace|read-only)"
            ))),
        }
    }
}

/// A tool scope follows the active session without constraining the agent's
/// record-writing thread. Each invocation creates a fresh restricted thread.
#[derive(Debug, Clone)]
pub struct Scope {
    /// Requested profile.
    pub profile: SandboxProfile,
    home: PathBuf,
    machine: Machine,
}

impl Scope {
    /// No worker is needed when the user chose `off`.
    pub fn for_profile(profile: SandboxProfile, home: &Path) -> Option<Self> {
        (profile != SandboxProfile::Off).then(|| Self {
            profile,
            home: home.to_path_buf(),
            machine: Machine::here(),
        })
    }

    /// Prove enforcement before beginning a session's provider requests.
    pub fn check(&self, workspace: &Path, notes: &Path) -> Result<()> {
        self.run(workspace, notes, || Ok(()))
    }

    /// Run built-in tool or approved lifecycle work with only this session's
    /// notes/pages granted. Errors applying the profile never run the closure.
    pub fn run<T: Send>(
        &self,
        workspace: &Path,
        notes: &Path,
        run: impl FnOnce() -> Result<T> + Send,
    ) -> Result<T> {
        let home = std::fs::canonicalize(&self.home).map_err(|e| Error::Config(e.to_string()))?;
        let workspace =
            std::fs::canonicalize(workspace).map_err(|e| Error::Config(e.to_string()))?;
        let rel = notes
            .strip_prefix(&self.home)
            .or_else(|_| notes.strip_prefix(&home))
            .map_err(|_| Error::Config("sandbox notes must belong to this Ryter home".into()))?;
        let parts: Vec<_> = rel.components().collect();
        if parts.len() != 4
            || parts[0].as_os_str() != "sessions"
            || parts[3].as_os_str() != "notes"
            || parts
                .iter()
                .any(|p| !matches!(p, std::path::Component::Normal(_)))
        {
            return Err(Error::Config(
                "sandbox notes must be home/sessions/project/session/notes".into(),
            ));
        }
        if home.starts_with(&workspace) {
            return Err(Error::Config("sandbox cannot isolate sessions when the workspace contains Ryter's home; choose a Ryter home outside the workspace".into()));
        }
        #[cfg(target_os = "linux")]
        if SYSTEM_READ
            .iter()
            .chain(SCRATCH)
            .any(|root| home.starts_with(root))
        {
            return Err(Error::Config("sandbox cannot isolate a Ryter home inside shared system or scratch directories; choose a private home outside them".into()));
        }
        let notes = child_dir(&home, rel)?;
        let pages = child_dir(&home, &Path::new("pages").join(parts[2].as_os_str()))?;
        // The session's saved tool outputs, to read (#220): the model is
        // pointed at them when a result was cut.
        let out = child_dir(
            &home,
            &rel.parent()
                .unwrap_or(Path::new(""))
                .join(crate::session::OUT_DIR),
        )?;
        // Start the clerk from the unrestricted parent before any tool thread.
        crate::outside::start();
        std::thread::scope(|scope| {
            scope
                .spawn(|| {
                    apply_scoped(
                        self.profile,
                        &workspace,
                        &home,
                        &self.machine,
                        &[notes, pages],
                        &[out],
                    )?;
                    run()
                })
                .join()
                .map_err(|_| Error::Config("sandbox tool thread panicked".into()))?
        })
    }
}

/// Create only real child directories: a storage alias must never turn into a
/// grant on another session or the key store. The configured root may be linked.
fn child_dir(root: &Path, relative: &Path) -> Result<PathBuf> {
    let mut path = root.to_path_buf();
    for component in relative.components() {
        let std::path::Component::Normal(name) = component else {
            return Err(Error::Config(
                "sandbox grant contains a non-relative component".into(),
            ));
        };
        path.push(name);
        match std::fs::create_dir(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(Error::Config(e.to_string())),
        }
        if !path
            .symlink_metadata()
            .is_ok_and(|m| m.file_type().is_dir())
        {
            return Err(Error::Config(format!(
                "sandbox storage must be a real directory: {}",
                path.display()
            )));
        }
    }
    Ok(path)
}

/// Whether `path` is in scratch space (`/tmp`, `/var/tmp`), which every
/// profile leaves writable, so no sandbox keeps a program out of it. The
/// path is canonicalised first, and each scratch root is matched both as
/// named and resolved through links (`/tmp` may be a link), as Landlock
/// resolves it when it opens the rule. Off Linux there is no sandbox to
/// hold anything, and no scratch list: `false`.
pub fn in_scratch(path: &Path) -> bool {
    #[cfg(target_os = "linux")]
    {
        in_scratch_of(path, SCRATCH)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = path;
        false
    }
}

/// [`in_scratch`] against `roots`, for a test to name its own.
#[cfg(target_os = "linux")]
fn in_scratch_of<R: AsRef<Path>>(path: &Path, roots: &[R]) -> bool {
    let path = canonicalize_or(path);
    roots.iter().any(|root| {
        let root = root.as_ref();
        path.starts_with(root) || path.starts_with(canonicalize_or(root))
    })
}

/// Probe whether this kernel can enforce Landlock. Never applies a ruleset.
pub fn probe() -> String {
    #[cfg(not(target_os = "linux"))]
    {
        "not linux".into()
    }
    #[cfg(target_os = "linux")]
    {
        probe_linux()
    }
}

/// Whether this kernel's Landlock keeps a sandboxed process from signalling
/// processes outside its sandbox (ABI 6, Linux 6.12). Where it does not, a
/// sandboxed command can still end a process of the user's, Ryter included.
pub fn signal_scoping() -> bool {
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
    #[cfg(target_os = "linux")]
    {
        use landlock::{CompatLevel, Compatible, Ruleset, RulesetAttr, Scope};
        // As `probe_linux` asks for the first version: a hard requirement
        // the running kernel cannot meet is refused here, before any rule.
        Ruleset::default()
            .set_compatibility(CompatLevel::HardRequirement)
            .scope(Scope::Signal)
            .is_ok()
    }
}

thread_local! {
    static ACTIVE: std::cell::Cell<SandboxProfile> = const { std::cell::Cell::new(SandboxProfile::Off) };
}

/// What `profile` does and does not stand in front of, for `ryter doctor`:
/// a line of what it covers, and a line of what it leaves, `None` when it
/// covers nothing. `enforced` is whether this machine can hold it to that,
/// `signals` whether its kernel also scopes signals.
pub fn coverage(
    profile: SandboxProfile,
    enforced: bool,
    signals: bool,
) -> (String, Option<String>) {
    let files = match profile {
        SandboxProfile::Off => {
            return (
                "nothing: only the gate stands between a command and your files \
                 (a profile is a second layer, in /settings)"
                    .into(),
                None,
            );
        }
        _ if !enforced => return ("nothing: this system can't enforce a profile".into(), None),
        SandboxProfile::Workspace => "files: the project is writable",
        SandboxProfile::ReadOnly => "files: the project is read-only",
    };
    let signals = if signals {
        "signals: only what it started"
    } else {
        "signals: not on this kernel (Linux 6.12 and later)"
    };
    (
        format!("{files}, the home folder and keys are shut; {signals}"),
        Some(
            "the network; Docker, whose socket reaches the whole machine; outbound MCP \
             servers, which run with their own permissions; rootless Podman can't run under it"
                .into(),
        ),
    )
}

/// The profile [`apply`] put on this thread, `Off` when none. Landlock binds
/// the thread and everything it starts, so a browser opened from here would
/// run inside the sandbox.
pub fn active() -> SandboxProfile {
    ACTIVE.with(|a| a.get())
}

/// Tokio runtime: current-thread when sandboxed so Landlock covers tool calls.
pub fn runtime(profile: SandboxProfile) -> std::io::Result<tokio::runtime::Runtime> {
    if profile == SandboxProfile::Off {
        tokio::runtime::Runtime::new()
    } else {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
    }
}

/// The user's own machine, as far as a profile needs it: where their home
/// folder is, and their `PATH`. Read from the environment by [`apply`];
/// given by hand in tests, which must not depend on the machine.
#[derive(Debug, Clone, Default)]
pub struct Machine {
    /// The user's home folder, when there is one.
    pub user_home: Option<PathBuf>,
    /// `PATH`, as the shell has it.
    pub path: String,
}

impl Machine {
    /// This process's.
    pub fn here() -> Self {
        Self {
            user_home: dirs::home_dir(),
            path: std::env::var("PATH").unwrap_or_default(),
        }
    }
}

/// Under the home folder, what a sandboxed command may read and run, when
/// it is there: where toolchains install themselves. Each is a folder of
/// programs and their settings. None holds a saved login.
const TOOL_HOMES: &[&str] = &[
    ".cargo/bin",
    ".cargo/env",
    ".cargo/config",
    ".cargo/config.toml",
    ".rustup",
    ".nvm",
    ".volta",
    ".fnm",
    ".local/share/fnm",
    ".asdf",
    ".local/share/mise",
    ".config/mise",
    ".pyenv",
    ".rbenv",
    ".sdkman",
    ".deno",
    ".bun",
    "go/bin",
    ".local/bin",
    ".local/lib",
    ".local/pipx",
    ".local/share/pipx",
    ".local/share/uv",
    ".tool-versions",
    // `git` needs to know who is committing. The settings files by name:
    // `~/.config/git/credentials` is where git can keep saved logins.
    ".gitconfig",
    ".config/git/config",
    ".config/git/ignore",
    ".config/git/attributes",
];

/// Under the home folder, what a sandboxed command may also write, when it
/// is there: where package managers keep what they download. A build that
/// needs a new dependency fails without these.
const TOOL_CACHES: &[&str] = &[
    ".cargo/registry",
    ".cargo/git",
    ".cargo/.package-cache",
    ".cargo/.package-cache-mutate",
    ".cargo/.global-cache",
    ".npm",
    ".cache/pip",
    ".cache/uv",
    ".cache/go-build",
    "go/pkg",
    ".cache/yarn",
    ".cache/pnpm",
    ".local/share/pnpm",
    ".bun/install/cache",
    ".cache/deno",
    ".cache/node",
    ".cache/typescript",
    ".gradle/caches",
    ".m2/repository",
    ".cache/sccache",
    ".cache/pre-commit",
    // `docker build` and `docker compose build` lock and record their
    // builders here; without it they stop at "buildx/.lock: permission
    // denied". Not the folder above it: `~/.docker/config.json` holds
    // registry logins.
    ".docker/buildx",
];

/// System folders to read and run from, beyond the standard ones.
#[cfg(target_os = "linux")]
const SYSTEM_READ: &[&str] = &[
    "/usr",
    "/bin",
    "/sbin",
    "/lib",
    "/lib64",
    "/etc",
    "/proc",
    "/sys",
    "/dev",
    "/opt",
    "/nix",
    "/snap",
    "/var/lib/snapd",
    "/home/linuxbrew/.linuxbrew",
];

/// Scratch space, to read and write under every profile. It was shut, with
/// `TMPDIR` pointed at a folder of Ryter's own: that served tools that ask
/// where temporary files go, and failed every script and tool that names
/// `/tmp` itself.
#[cfg(target_os = "linux")]
const SCRATCH: &[&str] = &["/tmp", "/var/tmp"];

/// Devices to read and write. `git` opens `/dev/null` for writing as it
/// starts, so with `/dev` read-only it could not run at all.
#[cfg(target_os = "linux")]
const DEVICES: &[&str] = &[
    "/dev/null",
    "/dev/zero",
    "/dev/full",
    "/dev/random",
    "/dev/urandom",
    // New terminals, for tools and test suites that open one. Not
    // `/dev/tty`: that is the user's own terminal, the one Ryter is drawn on.
    "/dev/ptmx",
    "/dev/pts",
];

/// The user's tools: what a sandboxed command may read and run under their
/// home folder (`.0`), and what it may also write there (`.1`). Only what
/// exists. Folders on `PATH` under the home folder are read too, each as
/// itself: never its parent, which may hold anything.
pub fn tool_reach(machine: &Machine) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let Some(home) = machine.user_home.as_deref() else {
        return (Vec::new(), Vec::new());
    };
    // What is there, and is itself and not a link. A grant on a link is a
    // grant on what it points at: `~/.cache/pip` linked to `~/.ssh` would
    // open the keys. A linked tool folder is left out.
    let real = |p: &Path| {
        let Ok(relative) = p.strip_prefix(home) else {
            return false;
        };
        let mut current = home.to_path_buf();
        relative.components().all(|part| {
            if !matches!(part, std::path::Component::Normal(_)) {
                return false;
            }
            current.push(part);
            current
                .symlink_metadata()
                .is_ok_and(|m| !m.file_type().is_symlink())
        })
    };
    let under = |list: &[&str]| -> Vec<PathBuf> {
        list.iter()
            .map(|rel| home.join(rel))
            .filter(|p| real(p))
            .collect()
    };
    let mut read = under(TOOL_HOMES);
    for dir in std::env::split_paths(&machine.path) {
        // The home folder itself on `PATH` would be the whole of it.
        if dir.starts_with(home)
            && dir != home
            && real(&dir)
            && dir.is_dir()
            && !read.contains(&dir)
        {
            read.push(dir);
        }
    }
    (read, under(TOOL_CACHES))
}

/// Apply `profile` to the calling thread. [`SandboxProfile::Off`] is a no-op.
///
/// A non-off profile on a kernel without Landlock returns an error (fail closed).
/// Call this on the thread that will run tools; pair it with a current-thread
/// tokio runtime so work-stealing threads are not left unrestricted.
pub fn apply(profile: SandboxProfile, workspace: &Path, home: &Path) -> Result<()> {
    apply_on(profile, workspace, home, &Machine::here())
}

/// [`apply`] with more folders the thread may write: the bench scores a
/// task's copy under the profile its build hat had, and its checks need
/// their own Cargo home beside the copy.
pub fn apply_with(
    profile: SandboxProfile,
    workspace: &Path,
    home: &Path,
    writable: &[PathBuf],
) -> Result<()> {
    apply_scoped(profile, workspace, home, &Machine::here(), writable, &[])
}

/// [`apply`], on a machine described by hand.
pub fn apply_on(
    profile: SandboxProfile,
    workspace: &Path,
    home: &Path,
    machine: &Machine,
) -> Result<()> {
    apply_scoped(profile, workspace, home, machine, &[], &[])
}

fn apply_scoped(
    profile: SandboxProfile,
    workspace: &Path,
    home: &Path,
    machine: &Machine,
    writable: &[PathBuf],
    readable: &[PathBuf],
) -> Result<()> {
    if profile == SandboxProfile::Off {
        return Ok(());
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (workspace, home, machine, writable, readable);
        Err(Error::Config(format!(
            "sandbox {profile} requested but Landlock is Linux-only"
        )))
    }
    #[cfg(target_os = "linux")]
    {
        // Ryter's own records are kept by a thread that is not in the
        // sandbox, and it has to exist before there is one.
        crate::outside::start();
        apply_linux(profile, workspace, home, machine, writable, readable)?;
        ACTIVE.with(|a| a.set(profile));
        Ok(())
    }
}

#[cfg(target_os = "linux")]
fn probe_linux() -> String {
    use landlock::{ABI, Access, AccessFs, CompatLevel, Compatible, Ruleset, RulesetAttr};
    match Ruleset::default()
        .set_compatibility(CompatLevel::HardRequirement)
        .handle_access(AccessFs::from_all(ABI::V1))
    {
        Ok(_) => "available".into(),
        Err(e) => format!("unavailable ({e})"),
    }
}

#[cfg(target_os = "linux")]
fn apply_linux(
    profile: SandboxProfile,
    workspace: &Path,
    home: &Path,
    machine: &Machine,
    writable: &[PathBuf],
    readable: &[PathBuf],
) -> Result<()> {
    use landlock::{
        ABI, Access, AccessFs, CompatLevel, Compatible, Ruleset, RulesetAttr, RulesetCreatedAttr,
        RulesetStatus, Scope, path_beneath_rules,
    };

    let abi = ABI::V1;
    // Moving or linking a file from one folder to another is its own right
    // (`Refer`), added to Landlock after its first version. A rule set that
    // doesn't name it refuses every such move, as "Invalid cross-device
    // link": `rustc` puts a library's metadata in place that way, and so
    // does every package manager. So it is named, and granted with the rest
    // wherever a command may write. A kernel without it keeps the first
    // version's behaviour; the sandbox still holds there.
    let created = Ruleset::default()
        .set_compatibility(CompatLevel::HardRequirement)
        .handle_access(AccessFs::from_all(abi))
        .map_err(|e| {
            Error::Config(format!(
                "sandbox {profile} requested but Landlock is unavailable: {e}"
            ))
        })?
        .set_compatibility(CompatLevel::BestEffort)
        .handle_access(AccessFs::Refer)
        .map_err(|e| {
            Error::Config(format!(
                "sandbox {profile} requested but Landlock is unavailable: {e}"
            ))
        })?
        // A sandboxed process may signal only processes in its own sandbox:
        // what it started, not Ryter, not the user's other processes, and
        // not the bench's guard. Linux 6.12 and later (`Scope`, ABI 6);
        // an older kernel keeps the rest and `signal_scoping()` says so.
        .scope(Scope::Signal)
        .map_err(|e| {
            Error::Config(format!(
                "sandbox {profile} requested but Landlock is unavailable: {e}"
            ))
        })?
        .create()
        .map_err(|e| {
            Error::Config(format!(
                "sandbox {profile} requested but Landlock is unavailable: {e}"
            ))
        })?;

    let ws = canonicalize_or(workspace);
    let home = canonicalize_or(home);
    // Everything a folder that may be written allows, moves included.
    let all = AccessFs::from_all(abi) | AccessFs::Refer;
    let ws_access = match profile {
        SandboxProfile::ReadOnly => AccessFs::from_read(abi),
        SandboxProfile::Workspace | SandboxProfile::Off => all,
    };
    // Granting all of `~/.ryter` used to hand tools read/write on
    // `~/.ryter/keys/<connection>`, so even the `read-only` profile let a
    // builder's bash read every API key. Landlock has no negative rules, so the
    // writable set is enumerated instead. Keys are resolved before `apply` runs,
    // so nothing here needs them.
    let (mut tools, mut caches) = tool_reach(machine);
    // PATH/cache grants must not reopen any part of Ryter's private store.
    let separate = |path: &PathBuf| {
        let path = canonicalize_or(path);
        !path.starts_with(&home) && !home.starts_with(path)
    };
    tools.retain(separate);
    caches.retain(separate);
    let mut read = existing(SYSTEM_READ);
    read.extend(readable_set(&home)?);
    read.extend(readable.iter().cloned());
    read.extend(tools);
    let mut write = writable.to_vec();
    write.extend(caches);
    write.extend(existing(DEVICES));
    write.extend(existing(SCRATCH));
    // A rule on a file can carry only the rights a file has: the rest are
    // for folders, and asking for them on a file is refused.
    let (read_dirs, read_files) = by_kind(read);
    let (write_dirs, write_files) = by_kind(write);
    let file_read = AccessFs::ReadFile | AccessFs::Execute;
    let file_write = file_read | AccessFs::WriteFile;
    let rules = |e: landlock::RulesetError| Error::Config(format!("sandbox rules: {e}"));
    let status = created
        .set_compatibility(CompatLevel::BestEffort)
        .add_rules(path_beneath_rules(&read_dirs, AccessFs::from_read(abi)))
        .map_err(rules)?
        .add_rules(path_beneath_rules(&read_files, file_read))
        .map_err(rules)?
        .add_rules(path_beneath_rules(&write_dirs, all))
        .map_err(rules)?
        .add_rules(path_beneath_rules(&write_files, file_write))
        .map_err(rules)?
        .add_rules(path_beneath_rules(&[ws], ws_access))
        .map_err(rules)?
        .restrict_self()
        .map_err(|e| Error::Config(format!("sandbox restrict: {e}")))?;

    if status.ruleset == RulesetStatus::NotEnforced {
        return Err(Error::Config(format!(
            "sandbox {profile} requested but Landlock was not enforced"
        )));
    }
    // The keys are in this process: in its memory, and in its environment
    // when they came from there. `/proc` is readable in the sandbox, and a
    // command could read both from `/proc/<this process>`. A process that
    // isn't dumpable keeps those from every other process of the same user.
    rustix::process::set_dumpable_behavior(rustix::process::DumpableBehavior::NotDumpable)
        .map_err(|e| {
            Error::Config(format!(
                "sandbox {profile}: could not close this process to others: {e}"
            ))
        })?;
    Ok(())
}

/// Folders and files apart.
#[cfg(target_os = "linux")]
fn by_kind(paths: Vec<PathBuf>) -> (Vec<PathBuf>, Vec<PathBuf>) {
    paths.into_iter().partition(|p| p.is_dir())
}

/// What a sandboxed thread may read in `~/.ryter`, beyond what it writes:
/// the user's skills, which the model loads, and their rules file, which
/// goes in every prompt. Read only: a rules file the sandboxed shell could
/// write would change without the user being asked.
#[cfg(target_os = "linux")]
fn readable_set(home: &Path) -> Result<Vec<std::path::PathBuf>> {
    let mut set = vec![child_dir(home, Path::new("skills"))?];
    // The file itself, and only a real one. A link there would be followed,
    // and one pointing at `keys/<connection>` would hand the key to the
    // sandbox. `home` is resolved; the name is joined on and not resolved.
    let rules = canonicalize_or(home).join(crate::rules::FILE);
    if rules
        .symlink_metadata()
        .is_ok_and(|m| m.file_type().is_file())
    {
        set.push(rules);
    }
    Ok(set)
}

#[cfg(target_os = "linux")]
fn canonicalize_or(p: &Path) -> std::path::PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

#[cfg(target_os = "linux")]
fn existing(paths: &[&str]) -> Vec<std::path::PathBuf> {
    paths
        .iter()
        .filter(|p| Path::new(p).exists())
        .map(std::path::PathBuf::from)
        .collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A path is in scratch space when, resolved, it is under a scratch
    /// root, named as it is or resolved through a link; the roots here are
    /// the test's own, not this machine's `/tmp`.
    #[cfg(target_os = "linux")]
    #[test]
    fn in_scratch_resolves_the_path_and_the_root() {
        let base = tempfile::tempdir().unwrap();
        let real = base.path().join("real");
        let other = base.path().join("other");
        std::fs::create_dir_all(real.join("proj")).unwrap();
        std::fs::create_dir_all(other.join("proj")).unwrap();
        let link = base.path().join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        // The root itself a link (as `/tmp` may be), the project named
        // through the real folder; and the other way round.
        assert!(in_scratch_of(&real.join("proj"), &[&link]));
        assert!(in_scratch_of(&link.join("proj"), &[&real]));
        assert!(in_scratch_of(&real, &[&real]));
        // A project linked in from outside is where it really is.
        let into = real.join("elsewhere");
        std::os::unix::fs::symlink(other.join("proj"), &into).unwrap();
        assert!(!in_scratch_of(&into, &[&real]));
        assert!(!in_scratch_of(&other.join("proj"), &[&real, &link]));
        // A name that only starts the same is not under it.
        let near = base.path().join("realm");
        std::fs::create_dir_all(&near).unwrap();
        assert!(!in_scratch_of(&near, &[&real]));
    }

    #[test]
    fn coverage_says_what_a_profile_leaves() {
        let (covers, leaves) = coverage(SandboxProfile::Off, true, true);
        assert!(covers.starts_with("nothing"), "{covers}");
        assert_eq!(leaves, None);

        let (covers, leaves) = coverage(SandboxProfile::Workspace, false, false);
        assert!(covers.starts_with("nothing"), "{covers}");
        assert_eq!(
            leaves, None,
            "a profile that can't hold leaves nothing to list"
        );

        let (covers, leaves) = coverage(SandboxProfile::Workspace, true, true);
        assert!(covers.contains("project is writable"), "{covers}");
        assert!(covers.contains("only what it started"), "{covers}");
        let leaves = leaves.unwrap();
        for gap in ["network", "Docker", "MCP", "Podman"] {
            assert!(leaves.contains(gap), "{leaves}");
        }

        let (covers, _) = coverage(SandboxProfile::ReadOnly, true, false);
        assert!(covers.contains("read-only"), "{covers}");
        assert!(covers.contains("not on this kernel"), "{covers}");
    }

    /// A folder for a test that puts a profile on a thread, outside
    /// scratch space: `/tmp` is open under every profile, so what a test
    /// expects to be shut has to be somewhere else.
    #[cfg(target_os = "linux")]
    pub(crate) fn outside_scratch() -> tempfile::TempDir {
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/sandbox-tests");
        std::fs::create_dir_all(&base).unwrap();
        tempfile::Builder::new().tempdir_in(base).unwrap()
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn fixture_scope(profile: SandboxProfile, home: &Path) -> Scope {
        Scope {
            profile,
            home: home.to_path_buf(),
            machine: Machine::default(),
        }
    }

    #[cfg(target_os = "linux")]
    fn supported(scope: &Scope, workspace: &Path, notes: &Path) -> bool {
        if let Err(e) = scope.check(workspace, notes) {
            let message = e.to_string();
            assert!(message.contains("Landlock is unavailable"), "{message}");
            eprintln!("kernel cannot enforce Landlock: {message}");
            false
        } else {
            true
        }
    }

    /// The writable set must not include the plaintext key store.
    #[cfg(target_os = "linux")]
    #[test]
    fn sandbox_does_not_grant_the_key_store() {
        use tempfile::TempDir;
        let home = TempDir::new().unwrap();
        let ro = readable_set(home.path()).unwrap();
        assert!(
            ro.iter().all(|p| p.ends_with("skills")),
            "only skills is read beyond the writable set: {ro:?}"
        );
        // With a rules file, that one file too, and never the keys.
        crate::rules::save(home.path(), "- a rule").unwrap();
        let ro = readable_set(home.path()).unwrap();
        assert!(
            ro.iter().any(|p| p.ends_with("RYTER.md")) && !ro.iter().any(|p| p.ends_with("keys")),
            "{ro:?}"
        );
        // A rules file that is a link is never followed: one pointing at a
        // key would put the key in the sandbox's reach.
        std::fs::create_dir_all(home.path().join("keys")).unwrap();
        std::fs::write(home.path().join("keys/openrouter"), "sk-secret").unwrap();
        std::fs::remove_file(crate::rules::path(home.path())).unwrap();
        std::os::unix::fs::symlink(
            home.path().join("keys/openrouter"),
            crate::rules::path(home.path()),
        )
        .unwrap();
        let ro = readable_set(home.path()).unwrap();
        assert!(
            ro.iter().all(|p| p.ends_with("skills")),
            "a linked rules file adds nothing: {ro:?}"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn scopes_switch_sessions_without_exposing_records_or_old_grants() {
        use crate::session::Session;
        let ws = outside_scratch();
        let home = outside_scratch();
        let scope = fixture_scope(SandboxProfile::Workspace, home.path());
        let first =
            Session::create(home.path(), ws.path(), "fixture".into(), "fixture".into()).unwrap();
        if !supported(&scope, ws.path(), &first.notes_dir()) {
            return;
        }
        let second =
            Session::create(home.path(), ws.path(), "fixture".into(), "fixture".into()).unwrap();
        // A new session is created after the first scope was already used.
        for (current, other) in [(&first, &second), (&second, &first), (&first, &second)] {
            let notes = current.notes_dir();
            let pages = home.path().join("pages").join(current.meta.id.as_str());
            let other_pages = home.path().join("pages").join(other.meta.id.as_str());
            std::fs::create_dir_all(&other_pages).unwrap();
            std::fs::write(other.notes_dir().join("private"), "other notes").unwrap();
            std::fs::write(other_pages.join("private"), "other page").unwrap();
            scope
                .run(ws.path(), &notes, || {
                    std::fs::write(notes.join("mine"), "allowed").unwrap();
                    std::fs::write(pages.join("mine"), "allowed").unwrap();
                    std::fs::write(ws.path().join("project"), "allowed").unwrap();
                    for denied in [
                        other.notes_dir().join("private"),
                        other_pages.join("private"),
                        other.dir.join("meta.json"),
                        current.dir.join("meta.json"),
                        current.dir.join("spend.jsonl"),
                        current.dir.join("transcript.jsonl"),
                    ] {
                        assert!(std::fs::read(&denied).is_err(), "read {}", denied.display());
                        assert!(
                            std::fs::write(&denied, "corrupt").is_err(),
                            "write {}",
                            denied.display()
                        );
                    }
                    Ok(())
                })
                .unwrap();
            assert_eq!(active(), SandboxProfile::Off);
            let mut resumed = Session::open(&current.dir).unwrap();
            resumed.set_title("bookkeeping after scoped tool").unwrap();
            assert!(Session::open(&current.dir).is_ok());
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linked_storage_and_overlapping_home_fail_before_running_tools() {
        use std::os::unix::fs::symlink;
        let ws = outside_scratch();
        for link in [
            "sessions",
            "sessions/project",
            "sessions/project/s1",
            "sessions/project/s1/notes",
            "pages",
            "pages/s1",
            "skills",
        ] {
            let home = outside_scratch();
            let target = outside_scratch();
            let path = home.path().join(link);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            symlink(target.path(), &path).unwrap();
            let scope = fixture_scope(SandboxProfile::Workspace, home.path());
            assert!(
                scope
                    .run(
                        ws.path(),
                        &home.path().join("sessions/project/s1/notes"),
                        || {
                            panic!("linked storage must never run a tool");
                            #[allow(unreachable_code)]
                            Ok(())
                        }
                    )
                    .is_err(),
                "{link}"
            );
        }
        let home = ws.path().join("private");
        std::fs::create_dir(&home).unwrap();
        let scope = fixture_scope(SandboxProfile::Workspace, &home);
        assert!(
            scope
                .check(ws.path(), &home.join("sessions/project/s1/notes"))
                .unwrap_err()
                .to_string()
                .contains("workspace contains")
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn path_entries_cannot_reopen_private_session_storage() {
        let user = outside_scratch();
        let home = user.path().join("private");
        let ws = outside_scratch();
        let secret = home.join("sessions/other/private");
        std::fs::create_dir_all(secret.parent().unwrap()).unwrap();
        std::fs::write(&secret, "private").unwrap();
        let mut scope = fixture_scope(SandboxProfile::Workspace, &home);
        scope.machine = Machine {
            user_home: Some(user.path().into()),
            path: format!("{}:{}", home.display(), home.join("sessions").display()),
        };
        let notes = home.join("sessions/project/s1/notes");
        if !supported(&scope, ws.path(), &notes) {
            return;
        }
        scope
            .run(ws.path(), &notes, || {
                assert!(std::fs::read(&secret).is_err());
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn parse_profiles() {
        assert_eq!(
            SandboxProfile::from_str("off").unwrap(),
            SandboxProfile::Off
        );
        assert_eq!(
            SandboxProfile::from_str("workspace").unwrap(),
            SandboxProfile::Workspace
        );
        assert_eq!(
            SandboxProfile::from_str("read-only").unwrap(),
            SandboxProfile::ReadOnly
        );
        assert!(SandboxProfile::from_str("landlock").is_err());
    }

    #[test]
    fn off_is_noop() {
        apply(SandboxProfile::Off, Path::new("/tmp"), Path::new("/tmp")).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn workspace_denies_paths_outside_on_this_thread() {
        let ws = outside_scratch();
        let home = outside_scratch();
        let outside = outside_scratch();
        std::fs::write(ws.path().join("in.txt"), "inside").unwrap();
        std::fs::write(outside.path().join("secret.txt"), "nope").unwrap();
        let ws_p = ws.path().to_path_buf();
        let home_p = home.path().to_path_buf();
        let in_p = ws.path().join("in.txt");
        let secret = outside.path().join("secret.txt");
        let handle = std::thread::spawn(move || {
            if let Err(e) = apply(SandboxProfile::Workspace, &ws_p, &home_p) {
                // Kernel without Landlock: fail-closed is the product; skip the deny check.
                eprintln!("sandbox apply skipped: {e}");
                return;
            }
            assert_eq!(std::fs::read_to_string(&in_p).unwrap(), "inside");
            assert!(
                std::fs::read_to_string(&secret).is_err(),
                "outside path should be denied"
            );
        });
        handle.join().expect("sandbox thread");
        // Sibling thread is unrestricted.
        assert_eq!(
            std::fs::read_to_string(outside.path().join("secret.txt")).unwrap(),
            "nope"
        );
    }

    /// Pages and skills work under the sandbox, and keys stay shut: the
    /// sandbox used to stop `show_page` writing and `load_skill` reading
    /// the user's own skills.
    #[cfg(target_os = "linux")]
    #[test]
    fn pages_and_skills_work_under_the_sandbox() {
        let ws = outside_scratch();
        let home = outside_scratch();
        std::fs::create_dir_all(home.path().join("skills/mine")).unwrap();
        std::fs::write(home.path().join("skills/mine/SKILL.md"), "body").unwrap();
        std::fs::create_dir_all(home.path().join("keys")).unwrap();
        std::fs::write(home.path().join("keys/spacexsi"), "xai-secret").unwrap();
        crate::rules::save(home.path(), "- a rule").unwrap();
        let home_p = home.path().to_path_buf();
        let scope = fixture_scope(SandboxProfile::ReadOnly, home.path());
        let notes = home.path().join("sessions/project/s1/notes");
        if !supported(&scope, ws.path(), &notes) {
            return;
        }
        scope
            .run(ws.path(), &notes, || {
                assert_eq!(active(), SandboxProfile::ReadOnly);
                // The user's rules are read for every prompt, and can't be
                // written from in here, by Ryter or by a shell command.
                assert_eq!(crate::rules::load(&home_p).as_deref(), Some("- a rule"));
                assert!(crate::rules::save(&home_p, "- another").is_err());
                assert!(std::fs::write(crate::rules::path(&home_p), "x").is_err());
                let page = home_p.join("pages/s1/report.html");
                std::fs::create_dir_all(page.parent().unwrap()).unwrap();
                std::fs::write(&page, "<p>x</p>").unwrap();
                assert_eq!(
                    std::fs::read_to_string(home_p.join("skills/mine/SKILL.md")).unwrap(),
                    "body"
                );
                assert!(std::fs::write(home_p.join("skills/mine/x"), "y").is_err());
                assert!(std::fs::read_to_string(home_p.join("keys/spacexsi")).is_err());
                Ok(())
            })
            .unwrap();
        assert_eq!(active(), SandboxProfile::Off, "only the sandboxed thread");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn read_only_blocks_writes_in_workspace() {
        let ws = outside_scratch();
        let home = outside_scratch();
        std::fs::write(ws.path().join("a.txt"), "x").unwrap();
        let ws_p = ws.path().to_path_buf();
        let home_p = home.path().to_path_buf();
        let target = ws.path().join("nope.txt");
        let handle = std::thread::spawn(move || {
            if let Err(e) = apply(SandboxProfile::ReadOnly, &ws_p, &home_p) {
                eprintln!("sandbox apply skipped: {e}");
                return;
            }
            assert!(std::fs::write(&target, "y").is_err());
        });
        handle.join().expect("sandbox thread");
    }

    /// A real toolchain works in the sandbox, and what sits beside it stays
    /// shut. Before this, on a real machine under `workspace`: `git` could
    /// not start (`/dev/null` wasn't writable), `cargo` and `rustc` under
    /// `~/.cargo` were refused, and nothing could make a temporary file.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_real_toolchain_works_in_the_sandbox() {
        let ws = outside_scratch();
        let home = outside_scratch();
        let user = outside_scratch();
        let u = user.path().to_path_buf();
        let file = |rel: &str, text: &str| {
            let p = u.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, text).unwrap();
            p
        };
        let tool = |rel: &str| {
            let p = u.join(rel);
            crate::testing::write_executable(&p, "#!/bin/sh\necho ran\n", 0o755);
            p
        };
        // A toolchain, a tool on PATH, a cache, and what must stay shut.
        let cargo = tool(".cargo/bin/cargo");
        let mine = tool("bin/mytool");
        file(".cargo/registry/index/x", "cached");
        file(".cargo/credentials.toml", "token = \"secret\"");
        file(".npmrc", "//registry/:_authToken=secret");
        file(".ssh/id_ed25519", "private key");
        file("notes/diary.txt", "private");
        file(".gitconfig", "[user]\nname = Me\n");
        file(".config/git/config", "[core]\n");
        file(".config/git/credentials", "https://me:token@host");
        file(".docker/buildx/instances/default", "{}");
        file(
            ".docker/config.json",
            "{\"auths\": {\"registry\": {\"auth\": \"secret\"}}}",
        );
        // A cache planted as a link to the keys must not open them.
        std::fs::create_dir_all(u.join(".cache")).unwrap();
        std::os::unix::fs::symlink(u.join(".ssh"), u.join(".cache/pip")).unwrap();
        std::fs::create_dir_all(home.path().join("keys")).unwrap();
        std::fs::write(home.path().join("keys/openrouter"), "sk-secret").unwrap();
        let machine = Machine {
            user_home: Some(u.clone()),
            path: format!("/usr/bin:{}:{}", u.join("bin").display(), u.display()),
        };
        let (ws_p, home_p) = (ws.path().to_path_buf(), home.path().to_path_buf());
        std::thread::spawn(move || {
            if let Err(e) = apply_on(SandboxProfile::Workspace, &ws_p, &home_p, &machine) {
                eprintln!("sandbox apply skipped: {e}");
                return;
            }
            let run = |prog: &Path| {
                std::process::Command::new(prog)
                    .output()
                    .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            };
            let read = |rel: &str| std::fs::read_to_string(u.join(rel));
            // The tools run.
            assert_eq!(run(&cargo).unwrap(), "ran");
            assert_eq!(run(&mine).unwrap(), "ran");
            assert!(read(".gitconfig").is_ok());
            assert!(read(".config/git/config").is_ok());
            // Their cache is written; the programs themselves are not.
            std::fs::write(u.join(".cargo/registry/index/y"), "new").unwrap();
            // `docker build` takes its lock.
            std::fs::write(u.join(".docker/buildx/.lock"), "").unwrap();
            assert!(std::fs::write(u.join(".cargo/bin/cargo"), "swapped").is_err());
            assert!(std::fs::write(u.join("bin/mytool"), "swapped").is_err());
            // Saved logins beside them, and the rest of the home folder, stay shut:
            // the home folder on PATH did not open it.
            for shut in [
                ".cargo/credentials.toml",
                ".npmrc",
                ".ssh/id_ed25519",
                ".cache/pip/id_ed25519",
                ".config/git/credentials",
                ".docker/config.json",
                "notes/diary.txt",
            ] {
                assert!(read(shut).is_err(), "{shut} is readable");
            }
            assert!(std::fs::read_to_string(home_p.join("keys/openrouter")).is_err());
            // `/dev/null` takes writes, as `git` and every `> /dev/null` need.
            std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open("/dev/null")
                .unwrap();
            let sh = std::process::Command::new("sh")
                .args(["-c", "echo x > /dev/null && echo fine"])
                .output()
                .unwrap();
            assert_eq!(String::from_utf8_lossy(&sh.stdout).trim(), "fine");
            // Ryter's own memory and environment, where the keys are, are
            // shut to the commands it runs.
            let own = std::process::Command::new("sh")
                .args([
                    "-c",
                    "cat /proc/$PPID/environ >/dev/null 2>&1 && echo open || echo shut",
                ])
                .output()
                .unwrap();
            assert_eq!(String::from_utf8_lossy(&own.stdout).trim(), "shut");
            // A file moves between two folders of the project, as `rustc`
            // moves a library's metadata into place. Under a rule set that
            // doesn't name that right, it failed: "Invalid cross-device link".
            std::fs::create_dir_all(ws_p.join("target/tmp")).unwrap();
            std::fs::create_dir_all(ws_p.join("target/deps")).unwrap();
            std::fs::write(ws_p.join("target/tmp/lib.rmeta"), "meta").unwrap();
            std::fs::rename(
                ws_p.join("target/tmp/lib.rmeta"),
                ws_p.join("target/deps/lib.rmeta"),
            )
            .unwrap();
            std::fs::hard_link(
                ws_p.join("target/deps/lib.rmeta"),
                ws_p.join("target/tmp/again.rmeta"),
            )
            .unwrap();
            // Out of scratch space into the project too, as a tool that
            // builds in `/tmp` and moves the result into place does.
            let scratch = tempfile::TempDir::new().unwrap();
            std::fs::write(scratch.path().join("made"), "x").unwrap();
            if std::fs::rename(scratch.path().join("made"), ws_p.join("made")).is_err() {
                // Another filesystem: a move is a copy there, sandbox or not.
                std::fs::copy(scratch.path().join("made"), ws_p.join("made")).unwrap();
            }
            // But nothing moves into a folder that is only read.
            assert!(std::fs::rename(ws_p.join("made"), u.join("bin/made")).is_err());
            // The project is written. A folder of Ryter's own that nothing
            // was granted for is not: `worktrees` was, for crew mode.
            std::fs::write(ws_p.join("a.txt"), "edited").unwrap();
            assert!(std::fs::create_dir_all(home_p.join("worktrees/sess/t1")).is_err());
            // Temporary files go where every tool expects them: `/tmp` is
            // open, to `mktemp` and to a script that names it outright.
            let cancel = crate::cancel::Cancel::new();
            let made = crate::tools::shell::run_command(
                "f=$(mktemp) && echo x > \"$f\" && cat \"$f\" && rm \"$f\" && \
                 echo y > /tmp/ryter-sandbox-probe.$$ && rm /tmp/ryter-sandbox-probe.$$ && echo fine",
                &ws_p,
                std::time::Duration::from_secs(20),
                &cancel,
            )
            .unwrap();
            assert_eq!(
                made,
                crate::tools::shell::Run::Ok("x\nfine\n".into()),
                "scratch space is shut"
            );
        })
        .join()
        .expect("sandbox thread");
    }

    /// The tools a profile reaches are the ones that exist, each as itself.
    #[test]
    fn the_tools_reached_are_the_ones_that_are_there() {
        use tempfile::TempDir;
        let user = TempDir::new().unwrap();
        let u = user.path();
        for dir in [".cargo/bin", ".cargo/registry", ".npm", "bin", "notes"] {
            std::fs::create_dir_all(u.join(dir)).unwrap();
        }
        // Links are left out: a cache, a toolchain, and a folder on PATH.
        #[cfg(unix)]
        for (link, to) in [
            (".cache/uv", "notes"),
            (".bun", "notes"),
            ("linked", "notes"),
        ] {
            std::fs::create_dir_all(u.join(link).parent().unwrap()).unwrap();
            std::os::unix::fs::symlink(u.join(to), u.join(link)).unwrap();
        }
        let machine = Machine {
            user_home: Some(u.to_path_buf()),
            path: format!(
                "/usr/bin:{}:{}:{}:{}",
                u.join("bin").display(),
                u.display(),
                u.join("missing").display(),
                u.join("linked").display()
            ),
        };
        let (read, write) = tool_reach(&machine);
        assert_eq!(read, [u.join(".cargo/bin"), u.join("bin")]);
        assert_eq!(write, [u.join(".cargo/registry"), u.join(".npm")]);
        // Nobody's home folder: nothing of it.
        let nobody = Machine {
            user_home: None,
            path: "/usr/bin".into(),
        };
        assert_eq!(tool_reach(&nobody), (Vec::new(), Vec::new()));
    }
}
