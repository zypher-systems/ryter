//! Desktop notifications from the window (0.78.0, `[ui] notify`).
//!
//! Whether one is due, and its words, are ryter-app's
//! ([`ryter_app::notify`]), the same the TUI goes by. Here the window asks
//! the window manager for attention (an urgent task-bar entry, a bouncing
//! dock icon), and on Linux shows a native notification through the
//! desktop's notification service (`org.freedesktop.Notifications` over
//! D-Bus, with the `dbus` crate Tauri already links), so no plugin and no
//! program is needed.

use ryter_app::notify::{Alert, Note};
use ryter_core::config::UiConfig;

/// What reaches the person: the window's attention request and the native
/// notification. Tests put their own in its place, so none is ever shown.
pub trait Alerter {
    /// Ask the window manager to mark the window.
    fn attention(&mut self);
    /// Show `note` as a desktop notification.
    fn notify(&mut self, note: &Note);
}

/// Alert through `out` when `[ui]` wants `alert`, given whether the window
/// is in front. Returns whether it did.
pub fn alert(
    ui: &UiConfig,
    focused: Option<bool>,
    alert: Alert,
    session: &str,
    out: &mut impl Alerter,
) -> bool {
    if !ryter_app::notify::wanted(ui, focused, alert) {
        return false;
    }
    out.attention();
    out.notify(&ryter_app::notify::note(alert, session));
    true
}

/// The window's own [`Alerter`].
pub struct Window<'a>(pub &'a tauri::AppHandle);

impl Window<'_> {
    /// Whether the main window is in front; `None` when it can't be told.
    pub fn focused(&self) -> Option<bool> {
        use tauri::Manager;
        self.0
            .get_webview_window("main")
            .and_then(|w| w.is_focused().ok())
    }
}

impl Alerter for Window<'_> {
    fn attention(&mut self) {
        use tauri::Manager;
        if let Some(w) = self.0.get_webview_window("main") {
            let _ = w.request_user_attention(Some(tauri::UserAttentionType::Informational));
        }
    }

    fn notify(&mut self, note: &Note) {
        desktop::show(note.clone());
    }
}

#[cfg(target_os = "linux")]
mod desktop {
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::Duration;

    use dbus::arg::{PropMap, Variant};
    use ryter_app::notify::Note;

    /// The last notification shown: the next one takes its place rather
    /// than piling up.
    static LAST: AtomicU32 = AtomicU32::new(0);

    /// The desktop entry the window installs as, so the notification
    /// carries its name and icon.
    const DESKTOP_ENTRY: &str = "systems.zypher.ryter";

    /// Show `note` on a thread of its own: a slow or missing service never
    /// holds the session.
    pub fn show(note: Note) {
        let _ = std::thread::Builder::new()
            .name("ryter-notify".into())
            .spawn(move || {
                if let Err(e) = send(&note) {
                    eprintln!("ryter-gui: notification not shown: {e}");
                }
            });
    }

    fn send(note: &Note) -> Result<(), dbus::Error> {
        let conn = dbus::blocking::Connection::new_session()?;
        let proxy = conn.with_proxy(
            "org.freedesktop.Notifications",
            "/org/freedesktop/Notifications",
            Duration::from_secs(2),
        );
        let mut hints = PropMap::new();
        hints.insert(
            "desktop-entry".into(),
            Variant(Box::new(DESKTOP_ENTRY.to_string())),
        );
        let (id,): (u32,) = proxy.method_call(
            "org.freedesktop.Notifications",
            "Notify",
            (
                ryter_app::notify::TITLE,
                LAST.load(Ordering::Relaxed),
                "",
                note.title.as_str(),
                note.body.as_str(),
                Vec::<String>::new(),
                hints,
                -1i32,
            ),
        )?;
        LAST.store(id, Ordering::Relaxed);
        Ok(())
    }
}

/// Elsewhere the window's attention request is the alert: a native
/// notification there is for later.
#[cfg(not(target_os = "linux"))]
mod desktop {
    pub fn show(_note: ryter_app::notify::Note) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Seen {
        attention: u32,
        notes: Vec<Note>,
    }

    impl Alerter for Seen {
        fn attention(&mut self) {
            self.attention += 1;
        }
        fn notify(&mut self, note: &Note) {
            self.notes.push(note.clone());
        }
    }

    fn ui(notify: &str, unfocused_only: bool) -> UiConfig {
        UiConfig {
            notify: notify.into(),
            notify_unfocused_only: unfocused_only,
            ..UiConfig::default()
        }
    }

    #[test]
    fn the_default_shows_nothing() {
        let mut seen = Seen::default();
        for a in [Alert::Question, Alert::Done, Alert::Failed] {
            for focused in [None, Some(true), Some(false)] {
                assert!(!alert(&UiConfig::default(), focused, a, "", &mut seen));
            }
        }
        assert_eq!(seen.attention, 0);
        assert!(seen.notes.is_empty());
    }

    #[test]
    fn question_and_done_unfocused_both_alert() {
        let mut seen = Seen::default();
        let u = ui("question+done", true);
        assert!(alert(&u, Some(false), Alert::Question, "s", &mut seen));
        assert!(alert(&u, Some(false), Alert::Done, "s", &mut seen));
        assert_eq!(seen.attention, 2);
        assert_eq!(
            seen.notes
                .iter()
                .map(|n| n.body.as_str())
                .collect::<Vec<_>>(),
            ["A question is waiting for you.", "The turn is done."]
        );
        assert_eq!(seen.notes[0].title, "Ryter · s");
    }

    #[test]
    fn a_window_in_front_with_unfocused_only_shows_nothing() {
        let mut seen = Seen::default();
        let u = ui("question+done", true);
        assert!(!alert(&u, Some(true), Alert::Question, "", &mut seen));
        assert!(!alert(&u, None, Alert::Done, "", &mut seen));
        assert_eq!(seen.attention, 0);
        assert!(seen.notes.is_empty());
        // With it off, a window in front is told too.
        assert!(alert(
            &ui("question", false),
            Some(true),
            Alert::Question,
            "",
            &mut seen
        ));
        assert!(!alert(
            &ui("question", false),
            Some(true),
            Alert::Done,
            "",
            &mut seen
        ));
        assert_eq!(seen.attention, 1);
    }
}
