//! What a run produced, and the table it is read from.
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::task::Level;

/// One command of the hidden tests, as it went.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Check {
    pub command: String,
    /// `None`: it did not finish (timed out, or could not start).
    pub exit: Option<i32>,
    /// Its output, the end of it.
    pub output: String,
}

/// One task's run.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct TaskResult {
    pub name: String,
    pub title: String,
    pub level: Level,
    /// `None`: the task was not scored (skipped, or could not start).
    pub solved: Option<bool>,
    /// What Ryter's spend events summed to; `None` when a call went unpriced.
    pub usd: Option<f64>,
    /// Whether every spend event was complete.
    pub complete: bool,
    pub calls: u32,
    pub input_tokens: u64,
    pub cached_tokens: u64,
    pub output_tokens: u64,
    pub seconds: f64,
    pub timed_out: bool,
    pub cancelled: bool,
    /// The build hat's exit code.
    pub exit: Option<i32>,
    /// The files the model left changed.
    pub changed: Vec<String>,
    pub acceptance: Vec<Check>,
    /// Why it was not run or not scored.
    pub error: Option<String>,
    /// The guard that ends the model's processes was lost on this task:
    /// not scored, and the run and the comparison stop.
    #[serde(default)]
    pub guard_lost: bool,
    /// Each call's time to first token, where its spend event said
    /// (0.75.0).
    #[serde(default)]
    pub ttft_ms: Vec<u64>,
    /// Output tokens of the calls whose speed was measured, and the time
    /// they streamed from first token to end: tokens per second.
    #[serde(default)]
    pub generated_tokens: u64,
    #[serde(default)]
    pub generating_ms: u64,
}

impl TaskResult {
    /// Count one spend event: the call, its tokens and its speed. A call
    /// whose provider sent no usage carries Ryter's estimate (0.75.0),
    /// marked `estimated`; its counts are a guess, so they stay out of
    /// the task's tokens, as the 0 such a call recorded before did.
    pub(crate) fn count_spend(&mut self, event: &serde_json::Value) {
        self.calls += 1;
        if !event["estimated"].as_bool().unwrap_or(false) {
            self.input_tokens += event["input_tokens"].as_u64().unwrap_or(0);
            self.cached_tokens += event["cached_tokens"].as_u64().unwrap_or(0);
            self.output_tokens += event["output_tokens"].as_u64().unwrap_or(0);
        }
        self.count_speed(event);
    }

    /// Count one spend event's speed: its TTFT, and its output over the
    /// time it streamed, unless its counts were Ryter's estimate.
    pub(crate) fn count_speed(&mut self, event: &serde_json::Value) {
        let ttft = event["ttft_ms"].as_u64();
        if let Some(t) = ttft {
            self.ttft_ms.push(t);
        }
        let output = event["output_tokens"].as_u64().unwrap_or(0);
        let estimated = event["estimated"].as_bool().unwrap_or(false);
        if let Some(ms) = ryter_core::spend::generating_ms(ttft, event["duration_ms"].as_u64())
            .filter(|_| !estimated && output > 0)
        {
            self.generated_tokens += output;
            self.generating_ms += ms;
        }
    }

    pub(crate) fn skipped(name: &str, title: &str, level: Level, why: String) -> Self {
        TaskResult {
            name: name.to_string(),
            title: title.to_string(),
            level,
            solved: None,
            usd: None,
            complete: true,
            calls: 0,
            input_tokens: 0,
            cached_tokens: 0,
            output_tokens: 0,
            seconds: 0.0,
            timed_out: false,
            cancelled: false,
            exit: None,
            changed: Vec::new(),
            acceptance: Vec::new(),
            error: Some(why),
            guard_lost: false,
            ttft_ms: Vec::new(),
            generated_tokens: 0,
            generating_ms: 0,
        }
    }
}

/// A run: its settings, each task's result, and the totals.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Report {
    pub date: String,
    pub ryter: String,
    pub connection: String,
    pub model: String,
    /// The level run, or every level.
    pub level: Option<Level>,
    pub timeout_seconds: u64,
    pub sandbox: String,
    pub total_usd: f64,
    pub results: Vec<TaskResult>,
    /// Why the run ended before its last task.
    pub stopped: Option<String>,
    /// Where the run's logs are.
    pub directory: PathBuf,
    /// Why the report could not be written, when a save failed.
    #[serde(skip)]
    pub save_error: Option<String>,
    /// A task's guard was lost: processes the model started may run on, so
    /// no later model is run either.
    #[serde(default)]
    pub guard_lost: bool,
}

/// The numbers a run is read by.
#[derive(Clone, Debug, PartialEq)]
pub struct Summary {
    /// Tasks that were scored.
    pub tasks: usize,
    pub solved: usize,
    /// Everything the run spent, scored tasks and one cut short alike;
    /// `None` when a task that made calls went unpriced.
    pub usd: Option<f64>,
    pub usd_per_solved: Option<f64>,
    pub solved_per_usd: Option<f64>,
    pub median_minutes: Option<f64>,
    /// Median time to the first token over every call of the run.
    pub median_ttft_ms: Option<u64>,
    /// Output tokens a second over every call whose speed was measured.
    pub tokens_per_second: Option<f64>,
    pub timed_out: usize,
    pub skipped: usize,
}

impl Report {
    pub fn summary(&self) -> Summary {
        let scored: Vec<&TaskResult> = self.results.iter().filter(|r| r.solved.is_some()).collect();
        let solved = scored.iter().filter(|r| r.solved == Some(true)).count();
        // The cost is what was paid, whether or not the task was scored: a
        // task cut short after calls was paid for too.
        let paid: Vec<&TaskResult> = self.results.iter().filter(|r| r.calls > 0).collect();
        let priced = !paid.is_empty() && paid.iter().all(|r| r.usd.is_some());
        let usd = priced.then(|| paid.iter().map(|r| r.usd.unwrap_or(0.0)).sum::<f64>());
        let mut seconds: Vec<f64> = scored.iter().map(|r| r.seconds).collect();
        seconds.sort_by(f64::total_cmp);
        let median = match seconds.len() {
            0 => None,
            n if n % 2 == 1 => Some(seconds[n / 2]),
            n => Some((seconds[n / 2 - 1] + seconds[n / 2]) / 2.0),
        };
        Summary {
            tasks: scored.len(),
            solved,
            usd,
            usd_per_solved: usd.filter(|_| solved > 0).map(|u| u / solved as f64),
            solved_per_usd: usd.filter(|u| *u > 0.0).map(|u| solved as f64 / u),
            median_minutes: median.map(|s| s / 60.0),
            median_ttft_ms: ryter_core::spend::median_ms(
                &mut self
                    .results
                    .iter()
                    .flat_map(|r| r.ttft_ms.iter().copied())
                    .collect::<Vec<_>>(),
            ),
            tokens_per_second: ryter_core::spend::tokens_per_second(
                self.results.iter().map(|r| r.generated_tokens).sum(),
                self.results.iter().map(|r| r.generating_ms).sum(),
            ),
            timed_out: scored.iter().filter(|r| r.timed_out).count(),
            skipped: self.results.len() - scored.len(),
        }
    }

    /// The table, as a file the user can paste anywhere.
    pub fn markdown(&self) -> String {
        let s = self.summary();
        let which = match self.level {
            Some(l) => format!("the {l} tasks"),
            None => "every task".to_string(),
        };
        let mut lines = vec![
            format!("# Ryter bench — {}", self.date),
            String::new(),
            format!(
                "Ryter {} on `{}` (connection `{}`), {which}; spent {}; {} s per task; one attempt per task; sandbox {}.",
                self.ryter,
                self.model,
                self.connection,
                usd(Some(self.total_usd)),
                self.timeout_seconds,
                self.sandbox
            ),
            String::new(),
            "| Solved | Cost | Cost per solved | Solved per $ | Median minutes | Median TTFT | Tokens/s | Timed out |"
                .into(),
            "|---|---|---|---|---|---|---|---|".into(),
            format!(
                "| {}/{} | {} | {} | {} | {} | {} | {} | {} |",
                s.solved,
                s.tasks,
                usd(s.usd),
                usd(s.usd_per_solved),
                one(s.solved_per_usd),
                one(s.median_minutes),
                ttft(s.median_ttft_ms),
                speed(s.tokens_per_second),
                s.timed_out
            ),
            String::new(),
            "| Task | Level | Result | Cost | Minutes |".into(),
            "|---|---|---|---|---|".into(),
        ];
        for r in &self.results {
            let result = match (r.solved, &r.error) {
                (Some(true), _) => "✓".to_string(),
                (Some(false), _) if r.timed_out => "✗ (timed out)".to_string(),
                (Some(false), _) if r.cancelled => "✗ (cancelled)".to_string(),
                (Some(false), _) => "✗".to_string(),
                (None, Some(e)) => format!("skipped: {e}"),
                (None, None) => "not run".to_string(),
            };
            lines.push(format!(
                "| {} | {} | {} | {} | {} |",
                r.name,
                r.level,
                result,
                usd(r.usd),
                if r.solved.is_some() {
                    one(Some(r.seconds / 60.0))
                } else {
                    "—".into()
                }
            ));
        }
        if let Some(why) = &self.stopped {
            lines.push(String::new());
            lines.push(format!("Stopped: {why}."));
        }
        lines.join("\n") + "\n"
    }

    /// Write `report.json` and `RESULTS.md` into `dir`; returns the table's path.
    pub fn save(&self, dir: &Path) -> std::io::Result<PathBuf> {
        std::fs::create_dir_all(dir)?;
        let json = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        std::fs::write(dir.join("report.json"), json + "\n")?;
        let md = dir.join("RESULTS.md");
        std::fs::write(&md, self.markdown())?;
        Ok(md)
    }

    /// One line for the chat or the terminal.
    pub fn headline(&self) -> String {
        let s = self.summary();
        let mut line = format!("{}/{} solved for {}", s.solved, s.tasks, usd(s.usd));
        if let Some(per) = s.solved_per_usd {
            line.push_str(&format!(", {per:.1} solved per dollar"));
        }
        if s.skipped > 0 {
            line.push_str(&format!(", {} skipped", s.skipped));
        }
        if let Some(why) = &self.stopped {
            line.push_str(&format!("; stopped: {why}"));
        }
        if let Some(e) = &self.save_error {
            line.push_str(&format!("; the report could not be written: {e}"));
        }
        line
    }

    /// Whether the run did not go to its end: stopped, or not saved.
    pub fn ended_early(&self) -> bool {
        self.stopped.is_some() || self.save_error.is_some()
    }
}

/// `$0.123`, or a dash.
pub fn usd(v: Option<f64>) -> String {
    v.map_or_else(|| "—".to_string(), |v| format!("${v:.3}"))
}

fn one(v: Option<f64>) -> String {
    v.map_or_else(|| "—".to_string(), |v| format!("{v:.1}"))
}

/// `1.2 s`, or a dash.
pub fn ttft(ms: Option<u64>) -> String {
    ms.map_or_else(
        || "—".to_string(),
        |ms| format!("{:.1} s", ms as f64 / 1000.0),
    )
}

/// `42`, or a dash.
pub fn speed(tps: Option<f64>) -> String {
    tps.map_or_else(|| "—".to_string(), |t| format!("{t:.0}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result(name: &str, solved: Option<bool>, usd: Option<f64>, seconds: f64) -> TaskResult {
        TaskResult {
            name: name.into(),
            title: name.into(),
            level: Level::Hard,
            solved,
            usd,
            complete: true,
            calls: if solved.is_some() { 3 } else { 0 },
            input_tokens: 10,
            cached_tokens: 5,
            output_tokens: 2,
            seconds,
            timed_out: false,
            cancelled: false,
            exit: Some(0),
            changed: vec![],
            acceptance: vec![],
            error: solved
                .is_none()
                .then(|| "needs: cargo --version".to_string()),
            guard_lost: false,
            ttft_ms: Vec::new(),
            generated_tokens: 0,
            generating_ms: 0,
        }
    }

    fn cut_short(name: &str, usd: f64) -> TaskResult {
        let mut r = result(name, None, Some(usd), 30.0);
        r.calls = 3;
        r.cancelled = true;
        r.error = Some("cancelled".into());
        r
    }

    fn report() -> Report {
        Report {
            date: "2026-10-23".into(),
            ryter: "0.38.0".into(),
            connection: "anthropic".into(),
            model: "claude-sonnet-4-5".into(),
            level: Some(Level::Hard),
            timeout_seconds: 600,
            sandbox: "workspace".into(),
            total_usd: 0.3,
            results: vec![
                result("a", Some(true), Some(0.1), 60.0),
                result("b", Some(false), Some(0.2), 180.0),
                result("c", Some(true), Some(0.0), 120.0),
                result("d", None, None, 0.0),
            ],
            stopped: None,
            directory: PathBuf::from("/tmp/x"),
            save_error: None,
            guard_lost: false,
        }
    }

    #[test]
    fn the_summary_is_solved_over_cost_and_skips_what_was_not_scored() {
        let s = report().summary();
        assert_eq!((s.tasks, s.solved, s.skipped, s.timed_out), (3, 2, 1, 0));
        assert!((s.usd.unwrap() - 0.3).abs() < 1e-9);
        assert!((s.usd_per_solved.unwrap() - 0.15).abs() < 1e-9);
        assert!((s.solved_per_usd.unwrap() - 2.0 / 0.3).abs() < 1e-9);
        assert_eq!(s.median_minutes, Some(2.0));
        let mut r = report();
        r.results[0].usd = None;
        let s = r.summary();
        assert_eq!(
            (s.usd, s.usd_per_solved, s.solved_per_usd),
            (None, None, None)
        );
        assert_eq!(s.solved, 2);
        // A task cut short after calls is paid for, and the cost says so.
        let mut r = report();
        r.results.push(cut_short("e", 0.2));
        let s = r.summary();
        assert!((s.usd.unwrap() - 0.5).abs() < 1e-9, "{:?}", s.usd);
        assert!((s.usd_per_solved.unwrap() - 0.25).abs() < 1e-9);
        assert_eq!((s.tasks, s.solved, s.skipped), (3, 2, 2));
        let mut only = report();
        only.results = vec![cut_short("a", 0.3)];
        assert_eq!(only.summary().usd, Some(0.3));
        assert!(
            only.headline().starts_with("0/0 solved for $0.300"),
            "{}",
            only.headline()
        );
    }

    #[test]
    fn the_table_and_the_headline() {
        let md = report().markdown();
        assert!(md.contains("# Ryter bench — 2026-10-23"));
        assert!(md.contains("the hard tasks; spent $0.300"), "{md}");
        assert!(
            md.contains("| 2/3 | $0.300 | $0.150 | 6.7 | 2.0 | — | — | 0 |"),
            "{md}"
        );
        assert!(md.contains("| a | hard | ✓ | $0.100 | 1.0 |"), "{md}");
        assert!(md.contains("| b | hard | ✗ | $0.200 | 3.0 |"), "{md}");
        assert!(
            md.contains("| d | hard | skipped: needs: cargo --version | — | — |"),
            "{md}"
        );
        assert_eq!(
            report().headline(),
            "2/3 solved for $0.300, 6.7 solved per dollar, 1 skipped"
        );
        let mut r = report();
        r.stopped = Some("cancelled before e".into());
        assert!(r.markdown().ends_with("Stopped: cancelled before e.\n"));
        assert!(r.headline().ends_with("; stopped: cancelled before e"));
    }

    /// Median TTFT over every call of the run, and output tokens over the
    /// time they streamed; an estimate's counts are left out of the speed.
    #[test]
    fn median_ttft_and_tokens_per_second() {
        let mut r = report();
        let spend = |ttft: u64, duration: u64, output: u64, estimated: bool| {
            serde_json::json!({"kind": "spend", "ttft_ms": ttft, "duration_ms": duration,
                "output_tokens": output, "estimated": estimated})
        };
        r.results[0].count_speed(&spend(400, 2_400, 100, false));
        r.results[0].count_speed(&spend(600, 1_600, 100, false));
        r.results[1].count_speed(&spend(2_000, 3_000, 900, true));
        // An older Ryter's event has neither.
        r.results[1].count_speed(&serde_json::json!({"kind": "spend", "output_tokens": 5}));
        let s = r.summary();
        assert_eq!(s.median_ttft_ms, Some(600));
        assert!((s.tokens_per_second.unwrap() - 200.0 / 3.0).abs() < 1e-9);
        let md = r.markdown();
        assert!(md.contains("| 2.0 | 0.6 s | 67 | 0 |"), "{md}");
        // Read back from a report written before 0.75.0.
        let old = serde_json::to_value(&report().results[0]).unwrap();
        let mut old = old.as_object().unwrap().clone();
        for k in ["ttft_ms", "generated_tokens", "generating_ms"] {
            old.remove(k);
        }
        let back: TaskResult = serde_json::from_value(serde_json::Value::Object(old)).unwrap();
        assert!(back.ttft_ms.is_empty() && back.generating_ms == 0);
    }

    /// 0.75.0 review: an estimated call is counted as a call, and its
    /// guessed tokens are not added to the task's measured ones.
    #[test]
    fn an_estimate_is_not_counted_in_the_tokens() {
        let mut r = report().results.remove(0);
        let (calls, input, output) = (r.calls, r.input_tokens, r.output_tokens);
        r.count_spend(&serde_json::json!({"kind": "spend", "input_tokens": 100,
            "cached_tokens": 40, "output_tokens": 10}));
        r.count_spend(&serde_json::json!({"kind": "spend", "input_tokens": 50_000,
            "output_tokens": 300, "estimated": true}));
        assert_eq!(r.calls, calls + 2);
        assert_eq!(r.input_tokens, input + 100);
        assert_eq!(r.output_tokens, output + 10);
    }

    #[test]
    fn save_writes_both_files() {
        let dir = tempfile::tempdir().unwrap();
        let md = report().save(dir.path()).unwrap();
        assert_eq!(md, dir.path().join("RESULTS.md"));
        let back: Report =
            serde_json::from_str(&std::fs::read_to_string(dir.path().join("report.json")).unwrap())
                .unwrap();
        assert_eq!(back.results, report().results);
    }
}
