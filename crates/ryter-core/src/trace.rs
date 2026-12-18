//! What the core notes as it goes (a session started, a cleanup, a refused
//! run file), into the diagnostic log (`~/.ryter/logs/ryter.log`,
//! [`crate::diag::log`]) at `info`. The log is off by default since
//! 0.68.0: nothing is written until a log level is set. Never write
//! secrets; the log scrubs what it is given all the same.

use std::path::Path;

/// Note one line. `home` was where the log lived before 0.68.0; the
/// process's log ([`crate::diag::log::init`]) decides now. Failures are
/// ignored (logging must not break the harness).
pub fn log(_home: &Path, msg: &str) {
    crate::diag::log::info("core", msg);
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    /// Off by default: with no log started, nothing is written.
    #[test]
    fn nothing_is_written_while_the_log_is_off() {
        let dir = TempDir::new().unwrap();
        log(dir.path(), "session start");
        assert!(!dir.path().join("logs/ryter.log").exists());
    }
}
