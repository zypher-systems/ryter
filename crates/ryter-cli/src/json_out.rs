//! `--json` on `ryter sessions`, `spend`, `models`, `connections`,
//! `storage` and `doctor` (0.74.0), and `mcp list` (0.79.0): one JSON object on stdout, for scripts.
//!
//! Every object carries `"schema": 1`. A field is only ever added under it;
//! renaming or removing one raises the number. The fields are listed in
//! docs/guide.md, "JSON output". Amounts are USD as numbers, sizes are
//! bytes, times are unix milliseconds; what isn't known is `null`. The
//! doctor's object is ryter-app's, the one the window's Doctor sheet draws.

use std::collections::BTreeMap;
use std::path::Path;

use ryter_app::spend_view::SpendView;
use ryter_core::config::Config;
use ryter_core::llm::ModelInfo;
use ryter_core::project::ProjectSpend;
use ryter_core::session::{Meta, SessionInfo, SpendRecord};
use ryter_core::storage;
use serde_json::{Value, json};

/// The shape these objects have; see the module's note.
pub const SCHEMA: u32 = 1;

/// Unix millis written as a string (`created_at`, `ts`), as a number.
fn millis(s: &str) -> Option<u64> {
    s.trim().parse().ok()
}

fn mode_name(meta: &Meta) -> String {
    meta.mode
        .map_or(ryter_core::Role::Build, ryter_core::Role::hat)
        .to_string()
}

/// `ryter sessions --json`: this directory's sessions, newest first.
pub fn sessions(cwd: &Path, list: &[SessionInfo]) -> Value {
    let rows: Vec<Value> = list
        .iter()
        .map(|s| {
            json!({
                "id": s.meta.id.to_string(),
                "title": s.meta.title,
                "preview": s.preview,
                "mode": mode_name(&s.meta),
                "auto": s.meta.auto,
                "connection": s.meta.connection,
                "model": s.meta.model,
                "created_ms": millis(&s.meta.created_at),
                "updated_ms": millis(&s.meta.updated_at),
                "messages": s.messages,
                "spend_usd": s.meta.spend_usd_total,
                "spend_lower_bound": s.meta.spend_unknown,
            })
        })
        .collect();
    json!({ "schema": SCHEMA, "cwd": cwd.display().to_string(), "sessions": rows })
}

/// `ryter spend [<id>] --json`: one session's total and its calls, oldest
/// first, and (0.75.0) the review both screens show: ryter-app's
/// [`SpendView`], its groupings, hit rates, speeds and last cache miss as
/// top-level fields beside the ones above.
pub fn session_spend(meta: &Meta, log: &[SpendRecord]) -> Value {
    let calls: Vec<Value> = log
        .iter()
        .map(|r| {
            json!({
                "ts_ms": millis(&r.ts),
                "mode": r.role.to_string(),
                "connection": r.connection,
                "model": r.model,
                "input_tokens": r.input_tokens,
                "cached_tokens": r.cached_tokens,
                "cache_write_tokens": r.cache_write_tokens,
                "output_tokens": r.output_tokens,
                "usd": r.total_usd,
                "host": r.host,
                "incomplete": r.incomplete,
                "scout": r.scout,
                "forked": r.forked,
                "call": r.kind(),
                "ttft_ms": r.detail.ttft_ms,
                "duration_ms": r.detail.duration_ms,
                "turn": r.detail.turn,
                "tools": r.detail.tools,
                "mcp_servers": r.detail.mcp,
                "cache_change": r.detail.cache_change,
                "estimated": r.detail.estimated,
            })
        })
        .collect();
    let mut out = json!({
        "schema": SCHEMA,
        "session": meta.id.to_string(),
        "model": meta.model,
        "total_usd": meta.spend_usd_total,
        "lower_bound": meta.spend_unknown,
        "calls": calls,
    });
    if let (Some(out), Ok(Value::Object(view))) = (
        out.as_object_mut(),
        serde_json::to_value(SpendView::of(log)),
    ) {
        out.extend(view);
    }
    out
}

/// Crew mode's lead was written as `orchestrator`: said as the text says it.
fn modes(map: &BTreeMap<String, f64>) -> BTreeMap<String, f64> {
    let mut out = BTreeMap::new();
    for (k, v) in map {
        let k = if k == "orchestrator" { "lead" } else { k };
        *out.entry(k.to_string()).or_insert(0.0) += v;
    }
    out
}

/// `ryter spend --project --json`: this project across every session.
pub fn project_spend(p: &ProjectSpend) -> Value {
    json!({
        "schema": SCHEMA,
        "project": p.root.display().to_string(),
        "total_usd": p.total_usd,
        "this_month_usd": p.this_month(),
        "calls": p.calls,
        "unpriced_calls": p.unpriced_calls,
        "lower_bound": p.unpriced_calls > 0,
        "sessions": p.sessions,
        "by_mode": modes(&p.by_role),
        "by_model": p.by_model,
        "by_month": p.by_month,
    })
}

/// `ryter models --json`: what the connection's list said.
pub fn models(connection: &str, list: &[ModelInfo]) -> Value {
    let rows: Vec<Value> = list
        .iter()
        .map(|m| {
            json!({
                "id": m.id,
                "context_length": m.context_length,
                "input_per_million": m.input_per_million,
                "output_per_million": m.output_per_million,
                "cached_per_million": m.cached_per_million,
                "cache_write_per_million": m.cache_write_per_million,
            })
        })
        .collect();
    json!({ "schema": SCHEMA, "connection": connection, "models": rows })
}

/// `ryter connections --json`: every connection, and whether a key is
/// stored for it (never the key).
pub fn connections(cfg: &Config, has_key: impl Fn(&str) -> bool) -> Value {
    let rows: Vec<Value> = cfg
        .connections
        .iter()
        .map(|(name, c)| {
            json!({
                "name": name,
                "kind": c.kind.to_string(),
                "base_url": c.base_url,
                "model": c.default_model,
                "key_set": has_key(name),
                "default": *name == cfg.default_connection,
            })
        })
        .collect();
    json!({ "schema": SCHEMA, "default": cfg.default_connection, "connections": rows })
}

/// `ryter mcp list --json`: each outbound server, with the names of its
/// env variables (never their values: they are often keys).
pub fn mcp_servers(servers: &BTreeMap<String, ryter_core::config::McpServerConfig>) -> Value {
    let rows: Vec<Value> = servers
        .iter()
        .map(|(name, s)| {
            json!({
                "name": name,
                "command": s.command,
                "args": s.args,
                "enabled": s.enabled,
                "env": s.env.keys().collect::<Vec<_>>(),
                "timeout_secs": s.timeout_secs,
                "project": s.project,
            })
        })
        .collect();
    json!({ "schema": SCHEMA, "servers": rows })
}

/// `ryter storage --json`: the figures, and what each cleanup would
/// remove. Reads only, as the text does.
pub fn storage(report: &storage::Report) -> Value {
    use storage::{Cleanup, Hold};
    let checkpoints = report.checkpoints.as_ref().map(|refs| {
        json!({
            "count": refs.len(),
            "bytes": report.checkpoint_bytes,
            "in_use": report.count(Hold::InUse),
            "recent": report.count(Hold::Recent),
            "working": report.count(Hold::Working),
            "unreached": report.count(Hold::Free),
        })
    });
    let plan = |cleanup: Cleanup, key: &str, days: Option<u32>| {
        let p = storage::plan(report, cleanup, None);
        json!({
            "key": key,
            "days": days,
            "label": p.label(),
            "sessions": p.sessions.len(),
            "checkpoints": p.checkpoints.len(),
            "copies": p.copies.len(),
            "file_bytes": p.file_bytes(),
            "checkpoint_bytes": p.checkpoint_bytes,
        })
    };
    let mut cleanups = vec![plan(Cleanup::Unreachable, "unreachable", None)];
    for d in storage::AGES {
        cleanups.push(plan(Cleanup::OlderThan(d), "older", Some(d)));
    }
    cleanups.push(plan(Cleanup::Copies, "copies", None));
    json!({
        "schema": SCHEMA,
        "project": report.root.display().to_string(),
        "sessions": {
            "count": report.sessions.len(),
            "bytes": report.session_bytes(),
            "oldest_used_ms": report.oldest_ms(),
        },
        "copies": {
            "count": report.copies.len(),
            "bytes": report.copies.iter().map(|c| c.bytes).sum::<u64>(),
        },
        "checkpoints": checkpoints,
        "no_checkpoints_because": report.checkpoints.is_none().then(|| report.repo.reason()),
        "all_projects": { "sessions": report.all_sessions, "bytes": report.all_bytes },
        "cleanups": cleanups,
    })
}

/// Print `v` on one line, newline-ended.
pub fn print(v: &Value) {
    println!("{v}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_rows_keep_unknown_prices_as_null() {
        let v = models(
            "box",
            &[serde_json::from_value::<ModelInfo>(json!({
                "id": "m1",
                "context_length": 1000,
                "input_per_million": 1.5,
            }))
            .unwrap()],
        );
        assert_eq!(v["schema"], 1);
        assert_eq!(v["connection"], "box");
        assert_eq!(v["models"][0]["id"], "m1");
        assert_eq!(v["models"][0]["context_length"], 1000);
        assert_eq!(v["models"][0]["input_per_million"], 1.5);
        assert!(v["models"][0]["output_per_million"].is_null());
    }

    #[test]
    fn crew_lead_spend_is_named_lead() {
        let mut m = BTreeMap::new();
        m.insert("orchestrator".to_string(), 1.0);
        m.insert("build".to_string(), 2.0);
        let out = modes(&m);
        assert_eq!(out.get("lead"), Some(&1.0));
        assert_eq!(out.get("build"), Some(&2.0));
        assert!(!out.contains_key("orchestrator"));
    }

    #[test]
    fn connections_say_whether_a_key_is_set_and_never_the_key() {
        let cfg = Config::default();
        let v = connections(&cfg, |n| n == "openrouter");
        let rows = v["connections"].as_array().unwrap();
        assert!(!rows.is_empty());
        let or = rows.iter().find(|r| r["name"] == "openrouter").unwrap();
        assert_eq!(or["key_set"], true);
        for r in rows {
            assert!(r.get("key").is_none());
            assert_eq!(r["default"], r["name"] == v["default"]);
        }
    }
}
