//! The window's half of images and PDFs in a message (0.70.0): the tray
//! beside the composer as the page draws it, the thumbnails shown in a
//! bubble or under a tool row, and the file dialog behind Attach….
//!
//! What a file is gets decided here, from its bytes, never from what the
//! page says: the page hands over a pasted image's bytes, or Tauri a
//! dropped file's path, and `ryter_app::attach` reads, sniffs and sizes it
//! as the TUI's tray does.

use std::path::{Path, PathBuf};

use ryter_app::Attachments;
use ryter_core::media::{self, Part};
use serde_json::{Value, json};

/// The tray as the page draws it: each file's chip (`[image 1]`), its
/// label (`shot.png, 1 KB`) and, for an image, its thumbnail as a `data:`
/// URL (the window's CSP allows `data:` images, and nothing else is
/// needed).
pub fn tray_json(tray: &Attachments) -> Value {
    let items: Vec<Value> = tray
        .items()
        .iter()
        .map(|a| {
            json!({
                "id": a.id,
                "chip": a.chip(),
                "label": a.label(),
                "kind": if a.is_image() { "image" } else { "pdf" },
                "thumb": a.thumb(),
            })
        })
        .collect();
    json!({ "items": items })
}

/// What a message's parts look like in its bubble or under its tool row:
/// a label, and an image's thumbnail.
pub fn thumbs(parts: &[Part]) -> Vec<Value> {
    parts
        .iter()
        .map(|p| {
            let m = p.media();
            json!({
                "kind": if p.is_image() { "image" } else { "pdf" },
                "label": m.label(),
                "pages": m.pages,
                "url": if p.is_image() { m.data_url().ok() } else { None },
            })
        })
        .collect()
}

/// The parts tool call `id`'s result holds, read from the session's saved
/// transcript (the worker keeps the bytes; the event that names them holds
/// none). Only lines that name the call are parsed.
pub fn tool_parts(transcript: &Path, id: &str) -> Vec<Part> {
    let Ok(text) = std::fs::read_to_string(transcript) else {
        return Vec::new();
    };
    let messages: Vec<ryter_core::Message> = text
        .lines()
        .filter(|l| l.contains(id))
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    media::parts_of(&messages, Some(id)).to_vec()
}

/// The file `/attach <text>` names: a path as it would be pasted (quotes,
/// `file://`, `~/`; ryter-app's `pasted_path`), else the text as a path from
/// the project, so reading it says why it can't be sent.
pub fn typed_path(text: &str, cwd: &Path) -> PathBuf {
    if let Some(p) = ryter_app::attach::pasted_path(text, cwd) {
        return p;
    }
    let t = text.trim();
    match t.strip_prefix("~/") {
        Some(rest) => std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default()
            .join(rest),
        None => cwd.join(t),
    }
}

/// Add each file to the tray; the lines saying why one couldn't be added.
pub fn attach_paths(tray: &mut Attachments, paths: &[PathBuf]) -> Vec<String> {
    paths
        .iter()
        .filter_map(|p| tray.attach_path(p).err())
        .collect()
}

/// What went with a message and its words, kept until the worker stores
/// them.
#[derive(Debug, Clone)]
pub struct Handed {
    pub tray: Attachments,
    pub text: String,
    /// The turn that carries them has started. Until then an error or a
    /// turn's end is some earlier work's (a failed reconnect, a turn queued
    /// ahead), not this message's: nothing comes back for it.
    pub started: bool,
}

/// The files of the message on its way, if it had any.
pub type Sent = Option<Handed>;

/// The tray, to go with message `text`: it empties, and a copy is kept in
/// `sent` until the worker says it stored the files (its media event) or
/// the turn ends without them ([`take_back`]). The tray empties as the
/// shared [`Attachments::take`] empties it: chips number from 1 again, and
/// `pasted image N` keeps counting across messages, as in the TUI.
pub fn hand_over(tray: &mut Attachments, sent: &mut Sent, text: &str) -> Vec<Part> {
    if tray.is_empty() {
        return Vec::new();
    }
    let copy = tray.clone();
    let parts = tray.take();
    *sent = Some(Handed {
        tray: copy,
        text: text.to_string(),
        started: false,
    });
    parts
}

/// A turn started. The worker runs its work in order, so this is the turn
/// carrying the files handed over, unless another was queued ahead of it
/// (an inbound prompt sent in the same instant), which the events can't
/// tell apart.
pub fn turn_started(sent: &mut Sent) {
    if let Some(h) = sent {
        h.started = true;
    }
}

/// The turn that carried the files ended and they never got stored (a
/// model without vision refused them, at once): they go back in the tray,
/// and the message's words are returned for the box. Nothing comes back
/// before that turn started, and a tray filled since is left as it is.
pub fn take_back(tray: &mut Attachments, sent: &mut Sent) -> Option<String> {
    if !sent.as_ref().is_some_and(|h| h.started) {
        return None;
    }
    let Handed {
        tray: back, text, ..
    } = sent.take()?;
    if !tray.is_empty() {
        return None;
    }
    *tray = back;
    Some(text)
}

/// GTK's file dialog over `window`, for images and PDFs. What is chosen is
/// handed to `chosen` (the session's Attach). Runs on the main thread,
/// where Tauri runs a plain command.
#[cfg(target_os = "linux")]
pub fn choose_files(
    window: &tauri::WebviewWindow,
    chosen: impl Fn(Vec<PathBuf>) + 'static,
) -> Result<(), String> {
    use gtk::prelude::*;
    let parent = window.gtk_window().map_err(|e| e.to_string())?;
    let dialog = gtk::FileChooserNative::new(
        Some("Attach an image or PDF"),
        Some(&parent),
        gtk::FileChooserAction::Open,
        Some("Attach"),
        Some("Cancel"),
    );
    dialog.set_modal(true);
    dialog.set_select_multiple(true);
    let filter = gtk::FileFilter::new();
    filter.set_name(Some("Images and PDFs"));
    for t in [
        "image/png",
        "image/jpeg",
        "image/gif",
        "image/webp",
        "application/pdf",
    ] {
        filter.add_mime_type(t);
    }
    for p in ["*.png", "*.jpg", "*.jpeg", "*.gif", "*.webp", "*.pdf"] {
        filter.add_pattern(p);
    }
    dialog.add_filter(filter);
    if let Ok(cwd) = std::env::current_dir() {
        let _ = dialog.set_current_folder(cwd);
    }
    // Held until it answers, as the folder dialog is (projects.rs).
    let held = std::rc::Rc::new(std::cell::RefCell::new(Some(dialog.clone())));
    dialog.connect_response(move |d, response| {
        if response == gtk::ResponseType::Accept {
            let files: Vec<PathBuf> = d.filenames();
            if !files.is_empty() {
                chosen(files);
            }
        }
        d.destroy();
        held.borrow_mut().take();
    });
    dialog.show();
    Ok(())
}

#[cfg(not(target_os = "linux"))]
pub fn choose_files(
    _window: &tauri::WebviewWindow,
    _chosen: impl Fn(Vec<PathBuf>) + 'static,
) -> Result<(), String> {
    Err(NO_DIALOG.into())
}

/// Said where the window has no file dialog.
#[cfg_attr(target_os = "linux", allow(dead_code))]
pub const NO_DIALOG: &str = "There's no file dialog here yet: drop the file on the window, paste it, or type /attach <path>.";

/// Said when only images are sent while a turn runs: a steer is words
/// only, and the files wait in the tray for the next message.
pub const NOT_WHILE_BUSY: &str = "Images and PDFs go with a new message, not into a running turn: they wait beside the box until it ends, or stop it (Esc).";

/// Said when a message joins the queue with files in the tray: a queued
/// message is words only, and the files wait for the next message.
pub const NOT_QUEUED: &str =
    "Your words wait their turn; the images and PDFs wait for your next message.";

#[cfg(test)]
mod tests {
    use super::*;

    const PNG: &[u8] = media::SAMPLE_PNG;

    #[test]
    fn the_tray_is_drawn_with_chips_labels_and_thumbnails() {
        let mut tray = Attachments::default();
        tray.attach_bytes(PNG, "shot.png").unwrap();
        let pdf = b"%PDF-1.4\n1 0 obj << /Type /Page >> endobj\n%%EOF\n";
        tray.attach_bytes(pdf, "spec.pdf").unwrap();
        let v = tray_json(&tray);
        let items = v["items"].as_array().unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["chip"], "[image 1]");
        assert_eq!(items[0]["label"], "shot.png, 1 KB");
        assert!(
            items[0]["thumb"]
                .as_str()
                .unwrap()
                .starts_with("data:image/png;base64,")
        );
        assert_eq!(items[1]["chip"], "[pdf 2]");
        assert_eq!(items[1]["kind"], "pdf");
        assert!(items[1]["thumb"].is_null(), "a PDF has no thumbnail");
    }

    /// The page's bytes are checked here, by their first bytes, whatever
    /// the page called them: text named `x.png` is refused.
    #[test]
    fn pasted_bytes_are_sniffed_not_trusted() {
        let mut tray = Attachments::default();
        let fake = ryter_app::attach::FixedClipboard(Some(b"<svg>not a png</svg>".to_vec()));
        assert_eq!(tray.paste(&fake).unwrap_err(), ryter_app::attach::NO_IMAGE);
        let png = ryter_app::attach::FixedClipboard(Some(PNG.to_vec()));
        assert_eq!(tray.paste(&png).unwrap().name, "pasted image 1");
        // Too big: refused with its size.
        let mut big = PNG.to_vec();
        big.resize(media::IMAGE_MAX_BYTES as usize + 1, 0);
        let big = ryter_app::attach::FixedClipboard(Some(big));
        assert!(
            tray.paste(&big)
                .unwrap_err()
                .contains("an image is sent up to")
        );
        assert_eq!(tray.items().len(), 1);
    }

    /// A refused message gets its files and words back; one the worker
    /// stored doesn't (its media event took the copy).
    #[test]
    fn a_refused_message_gets_its_files_back() {
        let mut tray = Attachments::default();
        let mut sent: Sent = None;
        assert!(hand_over(&mut tray, &mut sent, "words only").is_empty());
        assert!(sent.is_none(), "nothing kept for a message with no files");
        tray.attach_bytes(PNG, "shot.png").unwrap();
        let parts = hand_over(&mut tray, &mut sent, "what is wrong?");
        assert_eq!(parts.len(), 1);
        assert!(tray.is_empty());
        turn_started(&mut sent);
        assert_eq!(
            take_back(&mut tray, &mut sent).as_deref(),
            Some("what is wrong?")
        );
        assert_eq!(tray.items()[0].chip(), "[image 1]");
        assert!(sent.is_none());
        // Stored: the media event took the copy, and the turn's end gives
        // nothing back.
        hand_over(&mut tray, &mut sent, "again");
        turn_started(&mut sent);
        sent.take();
        assert!(take_back(&mut tray, &mut sent).is_none());
        assert!(tray.is_empty());
    }

    /// An error from work queued before the message (a reconnect that
    /// failed) gives nothing back: the turn still runs and sends the files.
    #[test]
    fn nothing_comes_back_before_the_turn_starts() {
        let mut tray = Attachments::default();
        let mut sent: Sent = None;
        tray.attach_bytes(PNG, "shot.png").unwrap();
        hand_over(&mut tray, &mut sent, "look");
        assert!(take_back(&mut tray, &mut sent).is_none());
        assert!(tray.is_empty(), "the chip stays gone");
        assert!(sent.is_some(), "the copy is kept for the turn");
        turn_started(&mut sent);
        assert_eq!(take_back(&mut tray, &mut sent).as_deref(), Some("look"));
    }

    /// Sending empties the tray as the shared `take` does: chips number
    /// from 1 again, pasted images keep counting.
    #[test]
    fn pasted_images_keep_counting_across_messages() {
        let mut tray = Attachments::default();
        let mut sent: Sent = None;
        let png = ryter_app::attach::FixedClipboard(Some(PNG.to_vec()));
        assert_eq!(tray.paste(&png).unwrap().name, "pasted image 1");
        hand_over(&mut tray, &mut sent, "one");
        let next = tray.paste(&png).unwrap();
        assert_eq!(next.name, "pasted image 2");
        assert_eq!(next.chip(), "[image 1]");
    }

    #[test]
    fn dropped_and_typed_paths_are_read_from_disk() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        std::fs::write(p.join("a shot.png"), PNG).unwrap();
        std::fs::write(p.join("notes.txt"), "hi").unwrap();
        let mut tray = Attachments::default();
        let errs = attach_paths(&mut tray, &[p.join("a shot.png"), p.join("notes.txt")]);
        assert_eq!(tray.items().len(), 1);
        assert_eq!(errs.len(), 1);
        assert!(errs[0].contains("notes.txt"), "{errs:?}");
        assert_eq!(typed_path("'a shot.png'", p), p.join("a shot.png"));
        assert_eq!(typed_path("nope.png", p), p.join("nope.png"));
        assert!(tray.attach_path(&typed_path("nope.png", p)).is_err());
    }

    /// A tool's images are found in the saved transcript by its call id.
    #[test]
    fn a_tool_rows_images_come_from_the_transcript() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("transcript.jsonl");
        let part = media::from_bytes("x.png", PNG).unwrap();
        let tool = ryter_core::Message {
            role: "tool".into(),
            content: "x.png: PNG image".into(),
            tool_call_id: Some("call_7".into()),
            tool_calls: None,
            messages_blocks: None,
            reasoning_details: None,
            parts: vec![part],
        };
        let other = ryter_core::Message {
            tool_call_id: Some("call_8".into()),
            parts: Vec::new(),
            ..tool.clone()
        };
        let text = [&tool, &other]
            .iter()
            .map(|m| serde_json::to_string(m).unwrap())
            .collect::<Vec<_>>()
            .join("\n");
        std::fs::write(&path, text).unwrap();
        let parts = tool_parts(&path, "call_7");
        assert_eq!(parts.len(), 1);
        let t = thumbs(&parts);
        assert_eq!(t[0]["label"], "x.png, 1 KB");
        assert!(t[0]["url"].as_str().unwrap().starts_with("data:image/png"));
        assert!(tool_parts(&path, "call_8").is_empty());
        assert!(tool_parts(&dir.path().join("none"), "call_7").is_empty());
    }
}
