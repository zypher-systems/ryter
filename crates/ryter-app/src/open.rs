//! Opening what a reply names, for both screens: a file in the read-only
//! viewer or the user's editor, and a link in the system's browser. Each
//! is checked here first, so the TUI and the window refuse the same things
//! in the same words.
//!
//! A file opens when it is the project's and not secret (what the gate
//! holds secret: `.env`, keys, `.ssh/`, credentials, `~/.ryter/`). A file
//! outside the project opens only when the screen already showed it as the
//! user's own (the rules files the Context sheet lists; the user's own
//! `~/.ryter/RYTER.md` among them, once shown). A link opens only
//! when it is http, https or mailto.

use std::path::{Path, PathBuf};

use serde_json::Value;

/// Check that `path` (project-relative, or absolute) may be opened from
/// the project in `cwd`: the file as it really is (links followed), or why
/// not in the words both screens show.
pub fn check_open(cwd: &Path, path: impl AsRef<Path>) -> Result<PathBuf, String> {
    check_open_shown(cwd, path, &[])
}

/// [`check_open`], where `shown` are files outside the project the screen
/// already showed as the user's own: those open too, unless secret.
pub fn check_open_shown(
    cwd: &Path,
    path: impl AsRef<Path>,
    shown: &[PathBuf],
) -> Result<PathBuf, String> {
    let raw = path.as_ref();
    let said = raw.to_string_lossy();
    if said.trim().is_empty() {
        return Err("Not opened: no file was named.".into());
    }
    let refuse = |why: &str| Err(format!("Not opened: {said} is {why}."));
    let full = if raw.is_absolute() {
        raw.to_path_buf()
    } else {
        cwd.join(raw)
    };
    let root = cwd.canonicalize().unwrap_or_else(|_| cwd.to_path_buf());
    let real = full.canonicalize();
    let was_shown = real.as_ref().is_ok_and(|real| {
        shown
            .iter()
            .any(|s| s.canonicalize().is_ok_and(|s| s == *real))
    });
    // The user's own rules file, `~/.ryter/RYTER.md`, which the Context
    // sheet lists and shows: secret only because all of `~/.ryter/` is, so
    // it opens when the screen showed it. Judged by where it really is, so
    // a link named RYTER.md that goes anywhere else is judged as usual.
    let own_rules = was_shown && real.as_ref().is_ok_and(|r| is_own_rules(r));
    // As written: a name the gate holds secret is refused before anything
    // is looked at.
    if !own_rules && ryter_core::tools::is_secret_path(relative(&full, cwd, &root)) {
        return refuse("a secret file");
    }
    let Ok(real) = real else {
        return refuse("not there");
    };
    // As it really is: a link to a secret is a secret.
    if !own_rules && ryter_core::tools::is_secret_path(relative(&real, cwd, &root)) {
        return refuse("a secret file");
    }
    let inside = real.starts_with(&root);
    if !inside && !was_shown {
        return refuse("outside the project");
    }
    if !real.is_file() {
        return refuse("not a file");
    }
    Ok(real)
}

/// Whether `real` (links followed) is a `.ryter` folder's rules file,
/// `<home>/.ryter/RYTER.md`, in a place nothing else makes secret.
fn is_own_rules(real: &Path) -> bool {
    let Some(dir) = real.parent() else {
        return false;
    };
    real.file_name().and_then(|n| n.to_str()) == Some(ryter_core::rules::FILE)
        && dir.file_name().and_then(|n| n.to_str()) == Some(".ryter")
        && dir
            .parent()
            .is_some_and(|home| !ryter_core::tools::is_secret_path(home))
}

/// Whether the system's opener (xdg-open, `open`) would run `real` or
/// show it as a page rather than open it for editing: a file with an
/// execute bit, or one whose kind is a launcher, a script, a page or a
/// program. A screen with no editor of the user's own refuses these
/// rather than hand them to the opener.
pub fn runs_when_opened(real: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if std::fs::metadata(real).is_ok_and(|m| m.permissions().mode() & 0o111 != 0) {
            return true;
        }
    }
    let ext = real
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    matches!(
        ext.as_str(),
        "desktop"
            | "directory"
            | "jnlp"
            | "html"
            | "htm"
            | "xhtml"
            | "shtml"
            | "svg"
            | "svgz"
            | "xht"
            | "mht"
            | "mhtml"
            | "url"
            | "webloc"
            | "website"
            | "sh"
            | "bash"
            | "zsh"
            | "fish"
            | "command"
            | "tool"
            | "run"
            | "bin"
            | "appimage"
            | "flatpakref"
            | "flatpakrepo"
            | "deb"
            | "rpm"
            | "jar"
            | "exe"
            | "msi"
            | "bat"
            | "cmd"
            | "ps1"
            | "vbs"
            | "app"
            | "pkg"
            | "dmg"
            | "scpt"
            | "applescript"
            | "workflow"
            | "pdf"
    )
}

/// `path` relative to the project when it is in it, else as given.
fn relative<'a>(path: &'a Path, cwd: &Path, root: &Path) -> &'a Path {
    path.strip_prefix(root)
        .or_else(|_| path.strip_prefix(cwd))
        .unwrap_or(path)
}

/// Check that a link may go to the system's opener: http, https or mailto,
/// one word with no control characters. The link as it is, or why not.
pub fn check_link(url: &str) -> Result<String, String> {
    let u = url.trim();
    let refuse = || {
        let shown: String = u.chars().take(80).collect();
        Err(format!(
            "Not opened: only http, https and mailto links open ({shown})."
        ))
    };
    if u.is_empty() || u.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return refuse();
    }
    let lower = u.to_ascii_lowercase();
    let host = if let Some(rest) = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))
    {
        rest.split(['/', '?', '#']).next().unwrap_or("")
    } else if let Some(rest) = lower.strip_prefix("mailto:") {
        rest
    } else {
        return refuse();
    };
    if host.is_empty() {
        return refuse();
    }
    Ok(u.to_string())
}

/// A path as a reply or a tool row names it, split from its line:
/// `src/a.rs:42` → (`src/a.rs`, 42); `src/a.rs:10-20` and `src/a.rs:4:7`
/// take the first number. A path with no line is returned whole.
pub fn split_line(target: &str) -> (&str, Option<u32>) {
    let t = target.trim();
    let mut path = t;
    let mut line = None;
    // At most two `:N` parts (line, column), read from the end.
    for _ in 0..2 {
        let Some((head, tail)) = path.rsplit_once(':') else {
            break;
        };
        let first = tail.split('-').next().unwrap_or("");
        if head.is_empty() || first.is_empty() || !first.chars().all(|c| c.is_ascii_digit()) {
            break;
        }
        line = first.parse().ok().or(line);
        path = head;
    }
    (path, line.filter(|n| *n > 0))
}

/// The file a tool call works on, and the line it starts at, for a screen
/// that opens it from the call's row: a read's first file (at its offset),
/// an edit's or a write's file, a patch's first file. `None` for a call
/// that names no file.
pub fn tool_target(name: &str, args: &Value) -> Option<(String, Option<u32>)> {
    let text = |v: Option<&Value>| {
        v.and_then(Value::as_str)
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(str::to_string)
    };
    let line = |v: &Value| {
        v.get("offset")
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
            .filter(|n| *n > 0)
    };
    match name {
        "read_file" => {
            if let Some(reads) = ryter_core::tools::read_entries(args) {
                let first = reads.first()?;
                return Some((text(first.get("path"))?, line(first)));
            }
            let path = text(args.get("path").or_else(|| args.get("target_file")))?;
            Some((path, line(args)))
        }
        "write" | "search_replace" => Some((text(args.get("path"))?, None)),
        "patch" => {
            let first = args.get("files")?.as_array()?.first()?;
            Some((text(first.get("path"))?, None))
        }
        _ => None,
    }
}

/// Editors that draw in a terminal: the window, which has none, opens the
/// file with the system's opener instead.
const TERMINAL_EDITORS: &[&str] = &[
    "vi", "vim", "nvim", "nano", "pico", "emacs", "micro", "hx", "helix", "kak", "joe", "ne", "mg",
    "ed", "jed", "mcedit", "amp",
];

/// The program a command line runs (`/usr/bin/nvim -p` → `nvim`).
fn program(command: &str) -> Option<&str> {
    // `FOO=1 nvim` runs nvim; `C:\\…\\code.exe` is code.
    let first = command.split_whitespace().find(|w| !w.contains('='))?;
    let name = first.rsplit(['/', '\\']).next().unwrap_or(first);
    Some(name.strip_suffix(".exe").unwrap_or(name))
}

/// How an editor takes the line to open at: both screens read this one
/// table, so they open the same editors at the same line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineForm {
    /// `editor +LINE path`: vi, vim, nvim, emacs, nano, micro, kak and kin.
    Plus,
    /// `editor -g path:LINE`: VS Code and its forks.
    Goto,
    /// `editor path:LINE`: Sublime Text, Zed, Helix.
    Suffix,
    /// `editor -l LINE path`: Kate and KWrite.
    DashL,
    /// An editor Ryter doesn't know: the file alone, at no line.
    None,
}

/// The form `editor`'s program takes a line in, by its name (`code -w` is
/// `code`, `/usr/bin/nvim` is `nvim`).
pub fn line_form(editor: &str) -> LineForm {
    match program(editor).unwrap_or("") {
        "vi" | "vim" | "nvim" | "gvim" | "mvim" | "view" | "nvi" | "elvis" | "vis" | "emacs"
        | "emacsclient" | "nano" | "pico" | "micro" | "kak" | "ne" | "joe" | "jed" | "mg"
        | "mcedit" | "gedit" | "jove" | "mousepad" | "pluma" | "xed" | "geany" => LineForm::Plus,
        "code" | "code-insiders" | "codium" | "vscodium" | "cursor" | "windsurf" => LineForm::Goto,
        "subl" | "sublime_text" | "zed" | "zeditor" | "hx" | "helix" | "gnome-text-editor" => {
            LineForm::Suffix
        }
        "kate" | "kwrite" => LineForm::DashL,
        _ => LineForm::None,
    }
}

/// Whether an `$EDITOR` command draws in a terminal.
pub fn is_terminal_editor(command: &str) -> bool {
    program(command).is_some_and(|p| TERMINAL_EDITORS.contains(&p))
}

/// The editor command for a screen: `$VISUAL`, then `$EDITOR`, the first
/// that is set. With `graphical`, one that draws in a terminal is passed
/// over. `None`: the system's opener opens the file.
pub fn editor_command(env: impl Fn(&str) -> Option<String>, graphical: bool) -> Option<String> {
    ["VISUAL", "EDITOR"]
        .into_iter()
        .filter_map(env)
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .find(|v| !graphical || !is_terminal_editor(v))
}

/// The words to run `editor` on `path` at `line`, in the form each known
/// editor takes a line in (`+42 file`, `-g file:42`, `file:42`, `-l 42
/// file`). An editor not known gets the file alone. The command is split
/// on spaces: quoting in `$EDITOR` is not read.
pub fn editor_argv(editor: &str, path: &Path, line: Option<u32>) -> Vec<String> {
    let mut argv: Vec<String> = editor.split_whitespace().map(str::to_string).collect();
    let file = path.to_string_lossy().into_owned();
    match (line, line_form(editor)) {
        (Some(n), LineForm::Plus) => argv.extend([format!("+{n}"), file]),
        (Some(n), LineForm::Goto) => argv.extend(["-g".into(), format!("{file}:{n}")]),
        (Some(n), LineForm::Suffix) => argv.push(format!("{file}:{n}")),
        (Some(n), LineForm::DashL) => argv.extend(["-l".into(), n.to_string(), file]),
        (None, _) | (Some(_), LineForm::None) => argv.push(file),
    }
    argv
}

/// The line an editor opens a change at: the first changed line of hunk
/// `hunk` of `diff`, as the file is now. A removed line has no number in
/// the new file; the line after it does.
pub fn change_line(diff: &ryter_core::diff::FileDiff, hunk: usize) -> Option<usize> {
    use ryter_core::diff::LineKind;
    let lines = &diff.hunks.get(hunk)?.lines;
    let first = lines.iter().position(|l| l.kind != LineKind::Context)?;
    lines[first..]
        .iter()
        .find_map(|l| l.new)
        .or_else(|| {
            lines[..first]
                .iter()
                .rev()
                .find_map(|l| l.new.map(|n| n + 1))
        })
        .or(lines[first].old)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    fn project() -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir_all(tmp.path().join("p/src")).unwrap();
        fs::write(tmp.path().join("p/src/main.rs"), "fn main() {}\n").unwrap();
        fs::write(tmp.path().join("p/.env"), "KEY=1\n").unwrap();
        fs::write(tmp.path().join("p/id.pem"), "k\n").unwrap();
        fs::write(tmp.path().join("outside.txt"), "o\n").unwrap();
        tmp
    }

    #[test]
    fn the_projects_files_open_and_secrets_do_not() {
        let tmp = project();
        let cwd = tmp.path().join("p");
        let ok = check_open(&cwd, "src/main.rs").unwrap();
        assert_eq!(ok, cwd.join("src/main.rs").canonicalize().unwrap());
        assert!(check_open(&cwd, cwd.join("src/main.rs")).is_ok());
        for secret in [".env", "id.pem"] {
            let e = check_open(&cwd, secret).unwrap_err();
            assert_eq!(e, format!("Not opened: {secret} is a secret file."));
        }
        assert_eq!(
            check_open(&cwd, "src/nope.rs").unwrap_err(),
            "Not opened: src/nope.rs is not there."
        );
        assert_eq!(
            check_open(&cwd, "src").unwrap_err(),
            "Not opened: src is not a file."
        );
        assert_eq!(
            check_open(&cwd, "").unwrap_err(),
            "Not opened: no file was named."
        );
    }

    #[test]
    fn a_file_outside_opens_only_when_it_was_shown() {
        let tmp = project();
        let cwd = tmp.path().join("p");
        let out = tmp.path().join("outside.txt");
        assert_eq!(
            check_open(&cwd, "../outside.txt").unwrap_err(),
            "Not opened: ../outside.txt is outside the project."
        );
        assert!(check_open(&cwd, &out).is_err());
        let shown = vec![out.clone()];
        assert!(check_open_shown(&cwd, &out, &shown).is_ok());
        assert!(check_open_shown(&cwd, "../outside.txt", &shown).is_ok());
    }

    #[test]
    fn files_the_opener_would_run_are_known() {
        let tmp = project();
        let cwd = tmp.path().join("p");
        for (name, runs) in [
            ("run.desktop", true),
            ("page.html", true),
            ("x.JNLP", true),
            ("build.sh", true),
            ("notes.md", false),
            ("main.rs", false),
        ] {
            let p = cwd.join(name);
            fs::write(&p, "x\n").unwrap();
            assert_eq!(runs_when_opened(&p), runs, "{name}");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let p = cwd.join("tool.py");
            fs::write(&p, "print(1)\n").unwrap();
            assert!(!runs_when_opened(&p));
            fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
            assert!(runs_when_opened(&p));
        }
    }

    #[test]
    fn the_users_own_rules_file_opens_once_shown() {
        let tmp = project();
        let cwd = tmp.path().join("p");
        let home = tmp.path().join("home/.ryter");
        fs::create_dir_all(&home).unwrap();
        let rules = home.join("RYTER.md");
        fs::write(&rules, "my rules\n").unwrap();
        fs::write(home.join("settings.toml"), "k = 1\n").unwrap();
        // Not shown: secret like the rest of ~/.ryter.
        assert!(
            check_open(&cwd, &rules)
                .unwrap_err()
                .ends_with("a secret file.")
        );
        // Shown by the Context sheet: it opens.
        let shown = vec![rules.clone()];
        assert_eq!(
            check_open_shown(&cwd, &rules, &shown).unwrap(),
            rules.canonicalize().unwrap()
        );
        // Anything else in ~/.ryter stays shut, shown or not.
        let other = home.join("settings.toml");
        assert!(
            check_open_shown(&cwd, &other, std::slice::from_ref(&other))
                .unwrap_err()
                .ends_with("a secret file.")
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_rules_link_to_a_secret_stays_shut() {
        let tmp = project();
        let cwd = tmp.path().join("p");
        let home = tmp.path().join("home/.ryter");
        fs::create_dir_all(&home).unwrap();
        let ssh = tmp.path().join("home/.ssh");
        fs::create_dir_all(&ssh).unwrap();
        fs::write(ssh.join("RYTER.md"), "k\n").unwrap();
        let rules = home.join("RYTER.md");
        std::os::unix::fs::symlink(ssh.join("RYTER.md"), &rules).unwrap();
        assert!(
            check_open_shown(&cwd, &rules, std::slice::from_ref(&rules))
                .unwrap_err()
                .ends_with("a secret file.")
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_link_is_judged_by_where_it_goes() {
        let tmp = project();
        let cwd = tmp.path().join("p");
        std::os::unix::fs::symlink(tmp.path().join("outside.txt"), cwd.join("out")).unwrap();
        std::os::unix::fs::symlink(cwd.join(".env"), cwd.join("settings")).unwrap();
        assert!(
            check_open(&cwd, "out")
                .unwrap_err()
                .ends_with("outside the project.")
        );
        assert!(
            check_open(&cwd, "settings")
                .unwrap_err()
                .ends_with("a secret file.")
        );
    }

    #[test]
    fn only_web_and_mail_links_open() {
        for ok in [
            "https://example.com/a?b#c",
            "http://localhost:8080",
            "mailto:someone@example.com",
            "HTTPS://Example.com",
        ] {
            assert_eq!(check_link(ok).as_deref(), Ok(ok), "{ok}");
        }
        for bad in [
            "javascript:alert(1)",
            "file:///etc/passwd",
            "data:text/html,x",
            "https://",
            "mailto:",
            "https://a b",
            "https://a\u{7}b",
            "",
            "ftp://x",
            "/etc/passwd",
        ] {
            let e = check_link(bad).unwrap_err();
            assert!(
                e.starts_with("Not opened: only http, https and mailto links open"),
                "{bad}"
            );
        }
    }

    #[test]
    fn a_line_is_split_from_its_path() {
        assert_eq!(split_line("src/a.rs:42"), ("src/a.rs", Some(42)));
        assert_eq!(split_line("src/a.rs:4:7"), ("src/a.rs", Some(4)));
        assert_eq!(split_line("src/a.rs:10-20"), ("src/a.rs", Some(10)));
        assert_eq!(split_line("src/a.rs"), ("src/a.rs", None));
        assert_eq!(split_line("C:x"), ("C:x", None));
        assert_eq!(split_line("a.rs:0"), ("a.rs", None));
    }

    #[test]
    fn a_tool_row_names_its_file() {
        assert_eq!(
            tool_target("read_file", &json!({"path": "src/a.rs", "offset": 40})),
            Some(("src/a.rs".into(), Some(40)))
        );
        assert_eq!(
            tool_target(
                "read_file",
                &json!({"paths": [{"path": "b.rs", "offset": 3}, "c.rs"]})
            ),
            Some(("b.rs".into(), Some(3)))
        );
        assert_eq!(
            tool_target("search_replace", &json!({"path": "x.rs"})),
            Some(("x.rs".into(), None))
        );
        assert_eq!(
            tool_target("patch", &json!({"files": [{"path": "y.rs"}]})),
            Some(("y.rs".into(), None))
        );
        assert_eq!(tool_target("bash", &json!({"command": "ls"})), None);
        assert_eq!(tool_target("write", &json!({"path": " "})), None);
    }

    #[test]
    fn the_window_passes_over_terminal_editors() {
        let env = |vars: &'static [(&'static str, &'static str)]| {
            move |k: &str| {
                vars.iter()
                    .find(|(n, _)| *n == k)
                    .map(|(_, v)| v.to_string())
            }
        };
        let both = env(&[("VISUAL", "nvim"), ("EDITOR", "code --wait")]);
        assert_eq!(editor_command(both, false).as_deref(), Some("nvim"));
        assert_eq!(editor_command(both, true).as_deref(), Some("code --wait"));
        let term = env(&[("EDITOR", "/usr/bin/vim")]);
        assert_eq!(editor_command(term, true), None);
        assert_eq!(editor_command(term, false).as_deref(), Some("/usr/bin/vim"));
        assert_eq!(editor_command(env(&[]), false), None);
    }

    #[test]
    fn each_editor_is_given_the_line_its_way() {
        let p = Path::new("/p/src/a.rs");
        assert_eq!(
            editor_argv("nvim", p, Some(7)),
            ["nvim", "+7", "/p/src/a.rs"]
        );
        assert_eq!(
            editor_argv("code --wait", p, Some(7)),
            ["code", "--wait", "-g", "/p/src/a.rs:7"]
        );
        assert_eq!(editor_argv("zed", p, Some(7)), ["zed", "/p/src/a.rs:7"]);
        assert_eq!(
            editor_argv("kate", p, Some(7)),
            ["kate", "-l", "7", "/p/src/a.rs"]
        );
        assert_eq!(
            editor_argv("someeditor", p, Some(7)),
            ["someeditor", "/p/src/a.rs"]
        );
        assert_eq!(editor_argv("vim", p, None), ["vim", "/p/src/a.rs"]);
    }
}
