//! Images and PDFs the user sends with a message (0.70.0), shared by both
//! screens: what was attached, the clipboard, and a path pasted or dropped.
//!
//! A screen keeps an [`Attachments`] tray beside its composer:
//!
//! - `/attach <path>`, a dropped file or a pasted path: [`Attachments::attach_path`];
//! - the paste-image key: [`Attachments::paste`] with a [`ClipboardProvider`]
//!   ([`SystemClipboard`] in the app, a fake in tests);
//! - bytes it already holds (the window's paste and drop events):
//!   [`Attachments::attach_bytes`];
//! - a chip's remove: [`Attachments::remove`].
//!
//! On send it moves the tray into [`crate::Work::Turn`]'s `attachments`
//! with [`Attachments::take`]. A model that can't take them refuses the
//! turn with a plain line ([`ryter_core::media::refusal`]); the tray is
//! already empty then, so a screen that wants the user to resend keeps a
//! copy ([`Attachments::parts`]) until the turn starts.
//!
//! Every error is a line a screen shows as it is: both say the same words.

use std::path::{Path, PathBuf};
use std::process::Command;

use ryter_core::media::{self, Part};

/// One file in the tray.
#[derive(Debug, Clone, PartialEq)]
pub struct Attachment {
    /// Its number in this tray, from 1: the chip says `[image 1]`.
    pub id: u32,
    /// Its name: the file's, or `pasted image 2`.
    pub name: String,
    /// `image/png` … `application/pdf`.
    pub media_type: String,
    /// Its size.
    pub bytes: u64,
    /// An image's size in pixels, when its header says.
    pub width: Option<u32>,
    /// An image's size in pixels, when its header says.
    pub height: Option<u32>,
    /// What is sent.
    pub part: Part,
}

impl Attachment {
    fn new(id: u32, part: Part) -> Self {
        let m = part.media();
        Self {
            id,
            name: m.name.clone(),
            media_type: m.media_type.clone(),
            bytes: m.bytes,
            width: m.width,
            height: m.height,
            part,
        }
    }

    /// Whether it is an image (else a PDF).
    pub fn is_image(&self) -> bool {
        self.part.is_image()
    }

    /// The chip both screens show: `[image 1]`, `[pdf 2]`.
    pub fn chip(&self) -> String {
        let kind = if self.is_image() { "image" } else { "pdf" };
        format!("[{kind} {}]", self.id)
    }

    /// `shot.png, 120 KB`: the chip's tooltip, the TUI's line under it.
    pub fn label(&self) -> String {
        self.part.media().label()
    }

    /// The image as a `data:` URL, for the window's thumbnail (its CSP
    /// allows `data:` images). `None` for a PDF.
    pub fn thumb(&self) -> Option<String> {
        if !self.is_image() {
            return None;
        }
        self.part.media().data_url().ok()
    }
}

/// The files waiting to go with the next message.
#[derive(Debug, Clone, Default)]
pub struct Attachments {
    items: Vec<Attachment>,
    next: u32,
    pasted: u32,
}

impl Attachments {
    /// What is waiting, in the order attached.
    pub fn items(&self) -> &[Attachment] {
        &self.items
    }

    /// Nothing waiting.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// A file, read now: a PNG, JPEG, GIF, WebP or PDF within the size
    /// limits, or a line saying why not.
    pub fn attach_path(&mut self, path: &Path) -> Result<&Attachment, String> {
        let part = media::from_path(path)?;
        Ok(self.push(part))
    }

    /// Bytes the screen already holds, named `name`. Over the limits, they
    /// are refused before anything is made of them.
    pub fn attach_bytes(&mut self, bytes: &[u8], name: &str) -> Result<&Attachment, String> {
        let part = media::from_bytes(name, bytes)?;
        Ok(self.push(part))
    }

    /// The clipboard's image, named `pasted image N`.
    pub fn paste(&mut self, clipboard: &dyn ClipboardProvider) -> Result<&Attachment, String> {
        let bytes = clipboard.image().map_err(|e| e.to_string())?;
        if media::sniff(&bytes).is_none() {
            return Err(NO_IMAGE.into());
        }
        let name = format!("pasted image {}", self.pasted + 1);
        let part = media::from_bytes(&name, &bytes)?;
        self.pasted += 1;
        Ok(self.push(part))
    }

    fn push(&mut self, part: Part) -> &Attachment {
        self.next += 1;
        self.items.push(Attachment::new(self.next, part));
        self.items.last().expect("just pushed")
    }

    /// Take attachment `id` out; whether it was there.
    pub fn remove(&mut self, id: u32) -> bool {
        let before = self.items.len();
        self.items.retain(|a| a.id != id);
        self.items.len() != before
    }

    /// Take the last one out: Backspace on an empty composer.
    pub fn pop(&mut self) -> Option<Attachment> {
        self.items.pop()
    }

    /// What would be sent, leaving the tray as it is.
    pub fn parts(&self) -> Vec<Part> {
        self.items.iter().map(|a| a.part.clone()).collect()
    }

    /// Everything, for [`crate::Work::Turn`]: the tray empties, and the
    /// numbering starts again at 1.
    pub fn take(&mut self) -> Vec<Part> {
        self.next = 0;
        std::mem::take(&mut self.items)
            .into_iter()
            .map(|a| a.part)
            .collect()
    }
}

/// Said when a message with images or PDFs is sent while a turn runs: a
/// steer is words only, so the message and its files wait. Both screens
/// say this.
pub const NOT_WHILE_BUSY: &str = "Images and PDFs go with a new message, not into a running turn: wait for it to end, or stop it (Esc).";

/// Said when the clipboard holds no image.
pub const NO_IMAGE: &str = "the clipboard holds no image";

/// Why the clipboard gave no image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClipboardError {
    /// No program to read it with: what to install, said whole.
    Missing(String),
    /// It holds something, but no image.
    NoImage,
    /// The program ran and failed.
    Failed(String),
    /// Its image is over the most an image is sent at: the bytes read
    /// before it was stopped.
    TooBig(u64),
}

impl std::fmt::Display for ClipboardError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Missing(what) => f.write_str(what),
            Self::NoImage => f.write_str(NO_IMAGE),
            Self::Failed(why) => write!(f, "couldn't read the clipboard: {why}"),
            Self::TooBig(read) => {
                f.write_str(&media::too_big("the clipboard's image", *read, false))
            }
        }
    }
}

/// Where a pasted image comes from. The app reads the system clipboard
/// ([`SystemClipboard`]); a test gives its own bytes, so nothing depends on
/// what this machine has installed.
pub trait ClipboardProvider: Send + Sync {
    /// The image on the clipboard, as its file's bytes (PNG for the
    /// programs Ryter runs).
    fn image(&self) -> Result<Vec<u8>, ClipboardError>;
}

/// A clipboard that always holds these bytes, or nothing: for tests and
/// for a screen's own paste event.
#[derive(Debug, Clone, Default)]
pub struct FixedClipboard(pub Option<Vec<u8>>);

impl ClipboardProvider for FixedClipboard {
    fn image(&self) -> Result<Vec<u8>, ClipboardError> {
        self.0.clone().ok_or(ClipboardError::NoImage)
    }
}

/// The system clipboard, read with `wl-paste` on Wayland and `xclip` on
/// X11 (`pngpaste` on macOS). Which programs exist is looked up on `PATH`
/// when it is read.
#[derive(Debug, Clone)]
pub struct SystemClipboard {
    /// Whether this is a Wayland session: `wl-paste` is tried first.
    pub wayland: bool,
    /// Where programs are looked for; `None` is this process's `PATH`.
    pub path: Option<std::ffi::OsString>,
}

impl Default for SystemClipboard {
    fn default() -> Self {
        Self::new()
    }
}

impl SystemClipboard {
    /// This session's clipboard.
    pub fn new() -> Self {
        Self {
            wayland: std::env::var_os("WAYLAND_DISPLAY").is_some(),
            path: None,
        }
    }

    /// The programs to try, in order, each with its arguments.
    fn readers(&self) -> Vec<(&'static str, &'static [&'static str])> {
        const WL: (&str, &[&str]) = ("wl-paste", &["--no-newline", "--type", "image/png"]);
        const XCLIP: (&str, &[&str]) = (
            "xclip",
            &["-selection", "clipboard", "-t", "image/png", "-o"],
        );
        const MAC: (&str, &[&str]) = ("pngpaste", &["-"]);
        if cfg!(target_os = "macos") {
            vec![MAC]
        } else if self.wayland {
            vec![WL, XCLIP]
        } else {
            vec![XCLIP, WL]
        }
    }

    fn find(&self, program: &str) -> Option<PathBuf> {
        let path = self.path.clone().or_else(|| std::env::var_os("PATH"))?;
        std::env::split_paths(&path)
            .map(|dir| dir.join(program))
            .find(|p| p.is_file())
    }
}

/// What to install when no clipboard program is there.
pub fn missing_clipboard_tool() -> String {
    if cfg!(target_os = "macos") {
        "pasting an image needs pngpaste (`brew install pngpaste`); or attach the file with /attach <path>".into()
    } else {
        "pasting an image needs wl-paste (the wl-clipboard package, on Wayland) or xclip (on X11), and neither is installed; install one, or attach the file with /attach <path>".into()
    }
}

impl ClipboardProvider for SystemClipboard {
    fn image(&self) -> Result<Vec<u8>, ClipboardError> {
        let Some((program, args)) = self
            .readers()
            .into_iter()
            .find_map(|(name, args)| self.find(name).map(|p| (p, args)))
        else {
            return Err(ClipboardError::Missing(missing_clipboard_tool()));
        };
        let failed =
            |e: std::io::Error| ClipboardError::Failed(format!("{}: {e}", program.display()));
        let mut child = Command::new(&program)
            .args(args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(failed)?;
        // Read no more than an image is sent at, and a byte past it to
        // know it is over: a huge clipboard is never held whole.
        let mut stdout = Vec::new();
        let read = child.stdout.take().map_or(Ok(0), |out| {
            use std::io::Read;
            out.take(media::IMAGE_MAX_BYTES + 1)
                .read_to_end(&mut stdout)
        });
        if stdout.len() as u64 > media::IMAGE_MAX_BYTES {
            let _ = child.kill();
            let _ = child.wait();
            return Err(ClipboardError::TooBig(stdout.len() as u64));
        }
        let status = child.wait().map_err(failed)?;
        read.map_err(failed)?;
        // Both programs fail when the clipboard has no PNG to give.
        if !status.success() || stdout.is_empty() {
            return Err(ClipboardError::NoImage);
        }
        Ok(stdout)
    }
}

/// A path pasted into the composer or dropped on the terminal, when it
/// names an image or PDF that exists: quotes, a `file://` prefix and
/// backslash-escaped spaces (how terminals paste a dropped file) are taken
/// off, and `~/` is the home folder. Relative paths start at `cwd`.
pub fn pasted_path(text: &str, cwd: &Path) -> Option<PathBuf> {
    let t = text.trim();
    if t.is_empty() || t.contains('\n') {
        return None;
    }
    let t = t
        .strip_prefix('\'')
        .and_then(|t| t.strip_suffix('\''))
        .or_else(|| t.strip_prefix('"').and_then(|t| t.strip_suffix('"')))
        .unwrap_or(t);
    let t = t.strip_prefix("file://").unwrap_or(t);
    let t = percent_spaces(&t.replace("\\ ", " "));
    let path = match t.strip_prefix("~/") {
        Some(rest) => std::env::var_os("HOME").map(PathBuf::from)?.join(rest),
        None => PathBuf::from(&t),
    };
    let path = if path.is_absolute() {
        path
    } else {
        cwd.join(path)
    };
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    let known = matches!(
        ext.as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "pdf"
    );
    (known && path.is_file()).then_some(path)
}

/// `%20` as a space, as a `file://` URL writes it.
fn percent_spaces(s: &str) -> String {
    s.replace("%20", " ")
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG: &[u8] = ryter_core::media::SAMPLE_PNG;

    #[test]
    fn a_tray_numbers_its_chips_and_empties_on_send() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("shot.png");
        std::fs::write(&file, PNG).unwrap();
        let mut tray = Attachments::default();
        let first = tray.attach_path(&file).unwrap();
        assert_eq!(first.chip(), "[image 1]");
        assert_eq!(first.label(), "shot.png, 1 KB");
        assert!(first.thumb().unwrap().starts_with("data:image/png;base64,"));
        let pdf = tray.attach_bytes(b"%PDF-1.4\n", "notes.pdf").unwrap();
        assert_eq!(pdf.chip(), "[pdf 2]");
        assert_eq!(pdf.thumb(), None);
        assert!(tray.remove(1));
        assert!(!tray.remove(1));
        assert_eq!(tray.take().len(), 1);
        assert!(tray.is_empty());
        let again = tray.attach_bytes(PNG, "x.png").unwrap();
        assert_eq!(again.id, 1, "numbering starts again after a send");
    }

    #[test]
    fn what_is_not_an_image_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("notes.txt");
        std::fs::write(&file, "hello").unwrap();
        let mut tray = Attachments::default();
        let why = tray.attach_path(&file).unwrap_err();
        assert_eq!(why, "notes.txt is not a PNG, JPEG, GIF, WebP or PDF file");
        let why = tray.attach_path(&dir.path().join("gone.png")).unwrap_err();
        assert!(why.contains("gone.png"), "{why}");
    }

    #[test]
    fn a_paste_comes_from_the_provider_it_is_given() {
        let mut tray = Attachments::default();
        let got = tray.paste(&FixedClipboard(Some(PNG.to_vec()))).unwrap();
        assert_eq!(got.name, "pasted image 1");
        let got = tray.paste(&FixedClipboard(Some(PNG.to_vec()))).unwrap();
        assert_eq!(got.name, "pasted image 2");
        assert_eq!(tray.paste(&FixedClipboard(None)).unwrap_err(), NO_IMAGE);
        let text = FixedClipboard(Some(b"just words".to_vec()));
        assert_eq!(tray.paste(&text).unwrap_err(), NO_IMAGE);
    }

    #[test]
    fn with_no_clipboard_program_it_says_what_to_install() {
        let empty = tempfile::tempdir().unwrap();
        let clip = SystemClipboard {
            wayland: true,
            path: Some(empty.path().as_os_str().to_owned()),
        };
        let why = clip.image().unwrap_err().to_string();
        if cfg!(target_os = "macos") {
            assert!(why.contains("pngpaste"), "{why}");
        } else {
            assert!(why.contains("wl-paste") && why.contains("xclip"), "{why}");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_system_clipboard_runs_the_program_for_the_session() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let png = dir.path().join("clip.png");
        std::fs::write(&png, PNG).unwrap();
        let script = |name: &str, body: &str| {
            let p = dir.path().join(name);
            std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        // On Wayland wl-paste is asked; xclip here would give nothing.
        script("wl-paste", &format!("cat '{}'", png.display()));
        script("xclip", "exit 1");
        let path = Some(dir.path().as_os_str().to_owned());
        let wayland = SystemClipboard {
            wayland: true,
            path: path.clone(),
        };
        assert_eq!(wayland.image().unwrap(), PNG);
        let x11 = SystemClipboard {
            wayland: false,
            path,
        };
        assert_eq!(x11.image().unwrap_err(), ClipboardError::NoImage);
        // An image over the limit is stopped once the limit is read past,
        // not read whole, and said with the limit.
        let big = dir.path().join("big.png");
        let mut bytes = PNG.to_vec();
        bytes.resize(media::IMAGE_MAX_BYTES as usize * 3, 0);
        std::fs::write(&big, &bytes).unwrap();
        script("wl-paste", &format!("cat '{}'", big.display()));
        let err = wayland.image().unwrap_err();
        assert_eq!(err, ClipboardError::TooBig(media::IMAGE_MAX_BYTES + 1));
        assert!(err.to_string().contains("an image is sent up to"), "{err}");
        let mut tray = Attachments::default();
        assert!(
            tray.paste(&wayland)
                .unwrap_err()
                .contains("the clipboard's image is")
        );
        assert!(tray.is_empty());
    }

    #[test]
    fn a_pasted_or_dropped_path_is_known_by_its_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("my shot.png");
        std::fs::write(&file, PNG).unwrap();
        let shown = file.display().to_string();
        assert_eq!(pasted_path(&shown, dir.path()), Some(file.clone()));
        assert_eq!(
            pasted_path(&format!("'{shown}'"), dir.path()),
            Some(file.clone())
        );
        let escaped = shown.replace(' ', "\\ ");
        assert_eq!(pasted_path(&escaped, dir.path()), Some(file.clone()));
        let url = format!("file://{}", shown.replace(' ', "%20"));
        assert_eq!(pasted_path(&url, dir.path()), Some(file.clone()));
        assert_eq!(pasted_path("my shot.png", dir.path()), Some(file));
        assert_eq!(pasted_path("look at this", dir.path()), None);
        assert_eq!(pasted_path("missing.png", dir.path()), None);
    }
}
