//! Diagnostics that stay on the machine (0.68.0): a rotating log in
//! `~/.ryter/logs` (off by default), a crash file when Ryter panics, and a
//! bug report the user saves and sends themselves.
//!
//! Nothing here sends anything anywhere. Nothing written holds an API key,
//! a token or the text of a message: every line goes through [`Scrubber`],
//! and the callers log what happened (a turn ended, a call failed), never
//! what was said. A session's transcript goes into a bug report only when
//! the user ticks the box for it.

pub mod bundle;
pub mod crash;
pub mod log;
pub mod scrub;

use std::path::{Path, PathBuf};

pub use log::{LEVELS, Level};
pub use scrub::Scrubber;

/// What a bug report says about itself, in its README.
pub const REDACTED_NOTE: &str = "Keys, tokens and passwords were taken out of every file \
     before it was written here. The transcript is in it only if you ticked the box. Ryter \
     sends nothing: this file stays on your machine until you send it yourself.";

/// `~/.ryter/logs`: the log files and the crash files.
pub fn logs_dir(home: &Path) -> PathBuf {
    home.join("logs")
}

/// Seconds since the Unix epoch, now.
pub fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// `2026-12-18T10:15:30Z` for `secs`: UTC, so a stamp needs no clock
/// lookup (a panic hook runs no `date`).
pub fn utc_stamp(secs: u64) -> String {
    let day = secs % 86_400;
    format!(
        "{}T{:02}:{:02}:{:02}Z",
        crate::prompt::civil_date(secs / 86_400),
        day / 3600,
        (day % 3600) / 60,
        day % 60
    )
}

/// `20261218-101530` for `secs` (UTC): what a crash file or a bug report
/// is named for, sorting as it was written.
pub fn file_stamp(secs: u64) -> String {
    utc_stamp(secs)
        .trim_end_matches('Z')
        .replace(['-', ':'], "")
        .replace('T', "-")
}

/// The OS and architecture, as a bug report and a crash file say them.
pub fn platform() -> String {
    format!("{} {}", std::env::consts::OS, std::env::consts::ARCH)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stamps_are_utc_and_sort() {
        // 2026-10-01 18:20:05 UTC.
        let t = 1_790_878_805;
        assert_eq!(utc_stamp(t), "2026-10-01T18:20:05Z");
        assert_eq!(file_stamp(t), "20261001-182005");
        assert!(file_stamp(t) < file_stamp(t + 1));
    }
}
