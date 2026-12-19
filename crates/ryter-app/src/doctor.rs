//! The doctor as every screen shows it: `/doctor` in the TUI, the window's
//! Doctor sheet, and `ryter doctor` (and its `--json`). One report, built
//! the same way for all three; only the drawing differs.

use std::path::Path;

use ryter_core::doctor::{self, Check, CheckStatus, DoctorOpts, Report};
use ryter_core::sandbox::SandboxProfile;
use serde_json::{Value, json};

/// The shape `ryter doctor --json` prints; raised only when a field is
/// renamed or removed, never for one added.
pub const JSON_SCHEMA: u32 = 1;

/// What one doctor pass reads.
pub struct Opts<'a> {
    /// `~/.ryter` (or `RYTER_HOME`).
    pub home: &'a Path,
    /// The project.
    pub cwd: &'a Path,
    /// Whether its `.ryter/` is trusted.
    pub trusted: bool,
    /// The Landlock profile a run would apply.
    pub sandbox: SandboxProfile,
    /// The connection a session starts on (or runs on): its row is the one
    /// [`doctor::reach`] answers.
    pub connection: &'a str,
}

/// Every check, with the connection's reach row still waiting: a screen
/// shows the rest at once and fills that row with [`answer`] when
/// [`doctor::reach`] returns (it can take seconds). No network here.
pub fn report(o: &Opts<'_>) -> Report {
    let mut report = doctor::run(DoctorOpts {
        home: o.home,
        cwd: o.cwd,
        trusted: o.trusted,
        sandbox: o.sandbox,
    });
    report.checks.push(doctor::reach_pending(o.connection));
    report
}

/// Put `row` (what [`doctor::reach`] answered) in the place of its waiting
/// row; added at the end when there is none.
pub fn answer(report: &mut Report, row: Check) {
    match report.checks.iter_mut().find(|c| c.name == row.name) {
        Some(c) => *c = row,
        None => report.checks.push(row),
    }
}

/// A check's status in the JSON: `ok`, `warn`, `fail`, or `pending` while
/// it is still being checked.
pub fn status_name(s: CheckStatus) -> &'static str {
    match s {
        CheckStatus::Ok => "ok",
        CheckStatus::Warn => "warn",
        CheckStatus::Fail => "fail",
        CheckStatus::Pending => "pending",
    }
}

/// The report as JSON: what the window's Doctor sheet draws and what
/// `ryter doctor --json` prints.
///
/// `{"schema": 1, "failed": bool, "checks": [{"name", "status", "detail"}]}`
pub fn json(report: &Report) -> Value {
    let checks: Vec<Value> = report
        .checks
        .iter()
        .map(|c| json!({ "name": c.name, "status": status_name(c.status), "detail": c.detail }))
        .collect();
    json!({ "schema": JSON_SCHEMA, "failed": report.failed(), "checks": checks })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts<'a>(home: &'a Path, cwd: &'a Path) -> Opts<'a> {
        Opts {
            home,
            cwd,
            trusted: false,
            sandbox: SandboxProfile::Off,
            connection: "openrouter",
        }
    }

    /// The reach row waits at the end, and its answer takes its place
    /// rather than adding a second one.
    #[test]
    fn the_reach_row_waits_then_is_answered_in_place() {
        let home = tempfile::tempdir().unwrap();
        let cwd = tempfile::tempdir().unwrap();
        let mut r = report(&opts(home.path(), cwd.path()));
        let last = r.checks.last().unwrap().clone();
        assert_eq!(last.name, "reach openrouter");
        assert_eq!(last.status, CheckStatus::Pending);
        let rows = r.checks.len();
        answer(
            &mut r,
            Check {
                name: "reach openrouter".into(),
                status: CheckStatus::Ok,
                detail: "answered".into(),
            },
        );
        assert_eq!(r.checks.len(), rows);
        assert_eq!(r.checks.last().unwrap().detail, "answered");
    }

    /// The JSON's field names are the documented ones.
    #[test]
    fn the_json_has_its_documented_fields() {
        let r = Report {
            checks: vec![
                Check {
                    name: "os".into(),
                    status: CheckStatus::Ok,
                    detail: "linux".into(),
                },
                doctor::reach_pending("openrouter"),
                Check {
                    name: "home".into(),
                    status: CheckStatus::Fail,
                    detail: "/nowhere".into(),
                },
            ],
        };
        let v = json(&r);
        assert_eq!(v["schema"], 1);
        assert_eq!(v["failed"], true);
        assert_eq!(v["checks"][0]["name"], "os");
        assert_eq!(v["checks"][0]["status"], "ok");
        assert_eq!(v["checks"][0]["detail"], "linux");
        assert_eq!(v["checks"][1]["status"], "pending");
        assert_eq!(v["checks"][2]["status"], "fail");
    }
}
