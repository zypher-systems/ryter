//! The prompt: shipped, or the user's (`~/.ryter/prompts/solo.md`), or the
//! project's (`.ryter/prompts/solo.md`), with what this session adds to it.

use std::fs;
use std::path::Path;

const SOLO: &str = include_str!("../../../prompts/solo.md");
const SCOUT: &str = include_str!("../../../prompts/scout.md");

/// The scout's brief, with the project's own instructions (`RYTER.md`)
/// after it: where things are is what those files say.
pub fn scout(project_root: Option<&Path>) -> String {
    let mut s = SCOUT.to_string();
    if let Some(instructions) = load_project_instructions(project_root) {
        s.push_str("\n\n## The project's own notes\n\n");
        s.push_str(&instructions);
    }
    s
}

/// The shipped prompt.
pub fn shipped() -> &'static str {
    SOLO
}

/// Load a prompt with overrides: project (if trusted) > user home > shipped.
pub fn load(home: &Path, project_root: Option<&Path>, trusted: bool) -> String {
    let name = "solo.md";
    if trusted {
        if let Some(root) = project_root {
            if let Ok(s) =
                crate::project_file::read(root, Path::new(".ryter/prompts/solo.md"), 48_000)
            {
                return s;
            }
        }
    }
    let user = home.join("prompts").join(name);
    if let Ok(s) = fs::read_to_string(&user) {
        return s;
    }
    SOLO.to_string()
}

/// `RYTER.md`, or `AGENTS.md` if that file is missing. Loaded from the project
/// root without a trust gate (markdown instructions, not executable hooks).
pub fn load_project_instructions(project_root: Option<&Path>) -> Option<String> {
    let root = project_root?;
    for name in ["RYTER.md", "AGENTS.md"] {
        if let Ok(s) = crate::project_file::read(root, Path::new(name), 48_000) {
            if !s.trim().is_empty() {
                return Some(s);
            }
        }
    }
    None
}

/// `YYYY-MM-DD` in UTC, from the system clock.
pub(crate) fn today_utc() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    civil_date(secs / 86_400)
}

/// Days since 1970-01-01 to a proleptic Gregorian date (Hinnant's algorithm).
pub(crate) fn civil_date(days: u64) -> String {
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// The system prompt for a conversation: the prompt, the date, the user's
/// rules, the project's instructions, the skills on offer, and the
/// project's memory. Nothing in it changes with the hat, so a hat switch
/// keeps the provider's cache.
pub fn system(home: &Path, project_root: Option<&Path>, trusted: bool) -> String {
    system_with(home, project_root, trusted, true)
}

/// [`system`], with Claude Code's rules and skills read or not
/// (`[features] claude`, #121).
pub fn system_with(
    home: &Path,
    project_root: Option<&Path>,
    trusted: bool,
    claude: bool,
) -> String {
    let mut s = load(home, project_root, trusted);
    s.push('\n');
    // Without it the model dated DECISIONS entries from its training data.
    // Changes once a day, so it costs the prompt cache nothing within a day.
    s.push_str(&format!("\nToday's date (UTC) is {}.\n", today_utc()));
    // The user's rules come before the project's, and say which wins. They
    // are part of the prompt, not a file to go and read: a model told to
    // read one may skip it, and tools can't read Ryter's home folder.
    if let Some((source, rules)) = crate::rules::load_with(home, claude) {
        let shown = crate::rules::shown_source(home, &source);
        let change = match source {
            crate::rules::Source::Own => {
                "Change them only with `update_rules`, after loading the `rules` skill.".to_string()
            }
            // Other tools read that file too: it is the user's to change.
            crate::rules::Source::Claude(_) => format!(
                "They are Claude Code's rules file, read while there is no `{}`; other tools \
                 read it too, so you don't change it: tell the user what to change.",
                crate::rules::shown(home)
            ),
            crate::rules::Source::Shared => "It is Claude Code's rules file too, which other \
                 tools read, so you don't change it: tell the user what to change."
                .to_string(),
        };
        s.push_str(&format!(
            "\n## The user's rules (every project)\nThe user's own standing rules, from \
             `{shown}`. Follow them in every project. Where this project's \
             instructions say otherwise, the project's win. {change}\n\n"
        ));
        s.push_str(&rules);
        s.push('\n');
    }
    if let Some(inst) = load_project_instructions(project_root) {
        s.push_str("\n## Project instructions\n");
        s.push_str(&inst);
        if !inst.ends_with('\n') {
            s.push('\n');
        }
    }
    // The decisions made in this project, in the prompt rather than a file
    // to go and read: a model told to read one may skip it, and a decision
    // it did not know of is one it redoes.
    if let Some(decided) =
        project_root.and_then(|root| crate::decisions::shown(root, crate::decisions::SHOWN_CHARS))
    {
        s.push_str(&format!(
            "\n## Decisions in this project\nFrom `{}`: where the work differed from an \
             approved plan, and the choices made in the work, each with its reason. A \
             decision recorded here was decided: build on it, and don't redo it unasked. \
             When the user changes one, record the new decision.\n\n",
            crate::decisions::FILE
        ));
        s.push_str(&decided);
        s.push('\n');
    }
    // Listed, not loaded: the model reads one with `load_skill` when a task
    // needs it. The list changes only when skills do, so the cache holds.
    let catalog = crate::skill::load_catalog_with(home, project_root, trusted, claude);
    // A skill with `paths` is offered where the work is, in a tool result
    // ([`crate::skill::Skill::covers`]), not here.
    let (by_path, skills): (Vec<&crate::skill::Skill>, Vec<&crate::skill::Skill>) = catalog
        .for_model()
        .into_iter()
        .partition(|sk| !sk.paths.is_empty());
    if !skills.is_empty() || !by_path.is_empty() {
        s.push_str(
            "\n## Skills\nInstructions for particular kinds of work. When a task matches \
             one, call load_skill with its name before you start, and follow it.\n",
        );
        for sk in skills {
            s.push_str(&format!("- {}: {}\n", sk.name, sk.description));
        }
        if !by_path.is_empty() {
            s.push_str(
                "Other skills cover particular files: the first time you read or change a \
                 file one covers, the tool's result names it.\n",
            );
        }
    }
    if let Some(mem) = crate::memory::load_project_memory(project_root) {
        s.push_str("\n## Project memory (roadmap, decisions, notes)\n");
        s.push_str("When the user asks why something is the way it is, read this and the files named in it. Update ROADMAP.md and DECISIONS.md as work changes.\n\n");
        s.push_str(&mem);
    }

    s
}

/// Whether `docker` and `podman` are on `path` (the `PATH` variable).
pub fn container_tools_in(path: Option<&std::ffi::OsStr>) -> (bool, bool) {
    let has = |name: &str| {
        path.is_some_and(|p| std::env::split_paths(p).any(|dir| dir.join(name).is_file()))
    };
    (has("docker"), has("podman"))
}

/// What the model is told about the machine it is on: which container tool
/// to use, and what a sandbox profile shuts.
///
/// - **Containers.** With both installed, models picked either, and a
///   project built with one was started with the other. Docker when it is
///   there.
/// - **The sandbox.** A command refused by the profile fails with
///   "Permission denied", and the model reported a broken tool or a missing
///   one. It is told what the profile shuts and where scratch space is.
/// - **Root.** A build that needed a system package (`alsa-lib-devel`) was
///   refused `sudo -n dnf install`, and the model spent fifteen calls
///   building around the missing headers. It is told the one spelling that
///   asks the user, and that a sandbox profile leaves no way to root.
pub fn machine((docker, podman): (bool, bool), sandbox: crate::sandbox::SandboxProfile) -> String {
    use crate::sandbox::SandboxProfile;
    let mut lines = Vec::new();
    match (docker, podman) {
        (true, true) => lines.push(
            "- Containers: Docker and Podman are both installed. Use Docker (`docker`, \
             `docker compose`) for everything, including what a project's files call \
             `podman`, unless the user asks for Podman."
                .to_string(),
        ),
        (true, false) => lines
            .push("- Containers: Docker is installed (`docker`, `docker compose`).".to_string()),
        (false, true) => lines.push(
            "- Containers: Podman is installed (`podman`, `podman compose`); Docker is not."
                .to_string(),
        ),
        (false, false) => {}
    }
    if sandbox != SandboxProfile::Off {
        let project = if sandbox == SandboxProfile::ReadOnly {
            "They can read the project and can't write it."
        } else {
            "They can write the project and the tools' download caches."
        };
        lines.push(format!(
            "- Sandbox: commands and file edits run under the `{sandbox}` profile, which the \
             user chose. {project} `/tmp` is open. The rest of the user's folder is shut: a \
             \"Permission denied\" there is the profile, not a broken or missing tool. If the \
             work needs more, say so: the user changes the profile in /settings. Docker's own \
             work is not limited by it."
        ));
    }
    if cfg!(unix) && sandbox == SandboxProfile::Off {
        lines.push(
            "- Root: when the work needs a system package or another command as root, the \
             build mode runs `sudo <command>`, written plainly with no options to sudo itself \
             and in a call of its own (`sudo dnf install -y alsa-lib-devel`). The user is asked, and types their \
             password in Ryter; you never see it. Ask once for what is needed instead of \
             building around a missing package. The other modes, and a run with nobody at \
             the screen, can't: name the command for the user."
                .to_string(),
        );
    } else if cfg!(unix) {
        lines.push(
            "- Root: `sudo` can't gain privilege under this profile. If the work needs a \
             system package, name the command for the user to run."
                .to_string(),
        );
    }
    if lines.is_empty() {
        String::new()
    } else {
        format!("\n## This machine\n{}\n", lines.join("\n"))
    }
}

/// [`machine`], for the machine and the thread this is called on.
pub fn machine_here() -> String {
    machine_for(crate::sandbox::active())
}

/// Machine guidance for the profile applied to scoped tool workers.
pub fn machine_for(profile: crate::sandbox::SandboxProfile) -> String {
    machine(
        container_tools_in(std::env::var_os("PATH").as_deref()),
        profile,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[cfg(unix)]
    #[test]
    fn project_links_never_enter_the_prompt() {
        use std::os::unix::fs::symlink;
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("project");
        let home = tmp.path().join("home");
        fs::create_dir_all(root.join(".ryter/prompts")).unwrap();
        fs::create_dir_all(&home).unwrap();
        let secret = tmp.path().join(".env");
        fs::write(&secret, "FAKE_PRIVATE_SENTINEL").unwrap();
        for file in [
            "RYTER.md",
            "AGENTS.md",
            "ROADMAP.md",
            "DECISIONS.md",
            ".ryter/prompts/solo.md",
        ] {
            symlink(&secret, root.join(file)).unwrap();
        }
        fs::create_dir(tmp.path().join("private-notes")).unwrap();
        fs::write(
            tmp.path().join("private-notes/secret.md"),
            "FAKE_PRIVATE_SENTINEL",
        )
        .unwrap();
        symlink(tmp.path().join("private-notes"), root.join("notes")).unwrap();
        for trusted in [false, true] {
            assert!(!system(&home, Some(&root), trusted).contains("FAKE_PRIVATE_SENTINEL"));
        }
        fs::remove_file(root.join("RYTER.md")).unwrap();
        fs::write(root.join("RYTER.md"), "PROJECT_INSTRUCTIONS").unwrap();
        assert!(system(&home, Some(&root), false).contains("PROJECT_INSTRUCTIONS"));
    }

    /// With both installed the model is told to use Docker; with one, which
    /// one; with neither, nothing. Under a sandbox profile it is told what
    /// is shut, so a refusal isn't reported as a missing tool.
    #[test]
    fn the_model_is_told_about_containers_and_the_sandbox() {
        use crate::sandbox::SandboxProfile;
        let both = machine((true, true), SandboxProfile::Off);
        assert!(
            both.starts_with("\n## This machine\n- Containers: Docker and Podman"),
            "{both}"
        );
        assert!(
            both.contains("Use Docker") && !both.contains("Sandbox"),
            "{both}"
        );
        let only_podman = machine((false, true), SandboxProfile::Off);
        assert!(only_podman.contains("Podman is installed") && !only_podman.contains("Use Docker"));
        assert!(machine((true, false), SandboxProfile::Off).contains("Docker is installed"));
        // Root is asked for one way, and not at all under a profile.
        let bare = machine((false, false), SandboxProfile::Off);
        if cfg!(unix) {
            assert!(
                bare.starts_with("\n## This machine\n- Root: ")
                    && bare.contains("`sudo <command>`"),
                "{bare}"
            );
        } else {
            assert_eq!(bare, "");
        }
        let boxed = machine((false, false), SandboxProfile::Workspace);
        assert!(
            boxed.contains("under the `workspace` profile")
                && boxed.contains("`/tmp` is open. The rest of the user's folder is shut")
                && boxed.contains("They can write the project"),
            "{boxed}"
        );
        if cfg!(unix) {
            assert!(
                boxed.contains("`sudo` can't gain privilege") && !boxed.contains("sudo <command>"),
                "{boxed}"
            );
        }
        let ro = machine((false, false), SandboxProfile::ReadOnly);
        assert!(
            ro.contains("can't write it") && ro.contains("`/tmp` is open"),
            "{ro}"
        );
    }

    #[test]
    fn container_tools_are_found_on_the_path() {
        let a = TempDir::new().unwrap();
        let b = TempDir::new().unwrap();
        std::fs::write(a.path().join("docker"), "").unwrap();
        std::fs::write(b.path().join("podman"), "").unwrap();
        let path = |dirs: &[&Path]| std::env::join_paths(dirs).unwrap();
        assert_eq!(
            container_tools_in(Some(&path(&[a.path(), b.path()]))),
            (true, true)
        );
        assert_eq!(container_tools_in(Some(&path(&[a.path()]))), (true, false));
        assert_eq!(container_tools_in(Some(&path(&[b.path()]))), (false, true));
        assert_eq!(container_tools_in(None), (false, false));
        // A folder named for the tool is not the tool.
        std::fs::create_dir(a.path().join("podman")).unwrap();
        assert_eq!(container_tools_in(Some(&path(&[a.path()]))), (true, false));
    }

    #[test]
    fn civil_dates_are_right_across_leap_years() {
        assert_eq!(civil_date(0), "1970-01-01");
        assert_eq!(civil_date(11_016), "2000-02-29");
        assert_eq!(civil_date(20_717), "2026-09-21");
        assert_eq!(civil_date(20_819), "2027-01-01");
    }

    /// Every mode is told where the plan and the decisions live, and no
    /// prompt names a mode that is gone.
    #[test]
    fn every_mode_is_told_about_the_plan_and_decisions_files() {
        let section = SOLO
            .split("## Ryter's files in the project")
            .nth(1)
            .and_then(|s| s.split("\n## ").next())
            .expect("the files section");
        for file in [".ryter/plan.md", ".ryter/decisions.md"] {
            assert!(section.contains(file), "{file}");
        }
        assert!(section.contains("build mode works from it"));
        let body = shipped();
        for gone in ["audit", "scribe", "file_audit", "VERDICT:"] {
            assert!(!body.contains(gone), "{gone}");
        }
        for tool in ["present_plan", "request_hat"] {
            assert!(body.contains(tool), "{tool}");
        }
    }

    #[test]
    fn user_override_wins() {
        let home = TempDir::new().unwrap();
        fs::create_dir_all(home.path().join("prompts")).unwrap();
        fs::write(home.path().join("prompts/solo.md"), "OVERRIDE").unwrap();
        assert_eq!(load(home.path(), None, false), "OVERRIDE");
    }

    #[test]
    fn project_override_only_when_trusted() {
        let home = TempDir::new().unwrap();
        let proj = TempDir::new().unwrap();
        fs::create_dir_all(proj.path().join(".ryter/prompts")).unwrap();
        fs::write(proj.path().join(".ryter/prompts/solo.md"), "PROJECT").unwrap();
        assert_eq!(load(home.path(), Some(proj.path()), false), shipped());
        assert_eq!(load(home.path(), Some(proj.path()), true), "PROJECT");
    }

    /// The project's memory is read when it is there, and never created:
    /// files appeared in the user's project on "are you there?".
    #[test]
    fn the_prompt_includes_the_roadmap_and_creates_nothing() {
        let home = TempDir::new().unwrap();
        let cwd = TempDir::new().unwrap();
        let sys = system(home.path(), Some(cwd.path()), false);
        assert!(!sys.contains("## Project memory (roadmap, decisions, notes)"));
        assert_eq!(fs::read_dir(cwd.path()).unwrap().count(), 0);
        fs::write(
            cwd.path().join("ROADMAP.md"),
            "# Roadmap\n## Now\n- custom flag\n",
        )
        .unwrap();
        let sys = system(home.path(), Some(cwd.path()), false);
        assert!(sys.contains("## Project memory (roadmap, decisions, notes)"));
        assert!(sys.contains("custom flag"));
        assert!(!cwd.path().join("DECISIONS.md").exists());
    }

    #[test]
    fn project_instructions_from_ryter_md() {
        let home = TempDir::new().unwrap();
        let cwd = TempDir::new().unwrap();
        fs::write(cwd.path().join("AGENTS.md"), "agents file").unwrap();
        fs::write(cwd.path().join("RYTER.md"), "never invent APIs").unwrap();
        let sys = system(home.path(), Some(cwd.path()), false);
        assert!(sys.contains("## Project instructions"));
        assert!(sys.contains("never invent APIs"));
        assert!(!sys.contains("agents file"));
    }

    /// The user's rules are in the prompt, ahead of the project's, with
    /// which wins said; no file, no section.
    #[test]
    fn the_users_rules_are_in_the_prompt() {
        let home = TempDir::new().unwrap();
        let cwd = TempDir::new().unwrap();
        fs::write(cwd.path().join("RYTER.md"), "never invent APIs").unwrap();
        let sys = |home: &Path| system(home, Some(cwd.path()), false);
        assert!(!sys(home.path()).contains("The user's rules"), "no file");
        crate::rules::save(home.path(), "- Use British spelling.").unwrap();
        let sys = sys(home.path());
        let rules = sys
            .find("## The user's rules (every project)")
            .expect("section");
        let project = sys.find("## Project instructions").unwrap();
        assert!(rules < project, "the user's rules come first");
        assert!(sys.contains("- Use British spelling."));
        assert!(sys.contains("the project's win") && sys.contains("`update_rules`"));
    }

    #[test]
    fn agents_md_when_ryter_md_absent() {
        let proj = TempDir::new().unwrap();
        fs::write(proj.path().join("AGENTS.md"), "from agents").unwrap();
        assert_eq!(
            load_project_instructions(Some(proj.path())).as_deref(),
            Some("from agents")
        );
    }
}
