//! The spend review (0.75.0): one session's spend log, grouped the ways
//! both screens and `ryter spend --json` show it. Nothing here draws, and
//! nothing here limits or warns: it says what was spent, how fast and how
//! well the provider's cache held, and nothing more.
//!
//! [`SpendView::of`] reads the rows; a screen that adds calls as they come
//! keeps the rows and makes the view again ([`record_of`] turns a spend
//! event into the row it was written as).
//!
//! How a row is counted:
//! - **Mode** is the mode it was spent in. A scout's, a side question's
//!   (`/btw`) and a draft's calls are counted in the mode that asked and
//!   are its sub-rows too. Compaction makes no model call, so it has no
//!   row: it shows as the reason for the cache miss after it.
//! - **Host** is `connection · host` where a router names who served the
//!   call (as the bill is explained), the connection alone otherwise.
//! - **Tool** is what the call's answer asked for. A call that asked for
//!   two tools is one call in each, its tokens and cost split evenly
//!   between them, so the rows add up to the total; `no tool` is a call
//!   that answered without one. **MCP server** is the same for the servers
//!   `use_tool` named, and lists only calls that named one.
//! - **Day** and **month** are UTC, as the project's month is.
//! - A row written before 0.75.0 has no turn, tools, speed or cache note:
//!   it is under `not recorded` where those are asked.
//!
//! The figures of a group:
//! - **Cache hit rate** is cached input tokens over input tokens, of the
//!   calls whose provider reported usage.
//! - **Median TTFT** is the median of the calls' time to first token.
//! - **Tokens per second** is the output tokens over the time from the
//!   first token to the end, summed over the calls that measured both
//!   ([`ryter_core::spend::tokens_per_second`]).
//! - **Estimated** is set when a call's provider reported no usage and the
//!   counts are Ryter's own (bytes / 4): the screens put `≈` before them.
//!   They are never priced from.

use serde::Serialize;

use ryter_core::Role;
use ryter_core::event::AgentEvent;
use ryter_core::session::{CallKind, SpendRecord};
use ryter_core::spend::{CacheChange, generating_ms, median_ms, tokens_per_second};

/// What a call that asked for no tool is listed as, under tools.
pub const NO_TOOL: &str = "no tool";
/// What a row from before 0.75.0 is listed as where it says nothing.
pub const NOT_RECORDED: &str = "not recorded";

/// What a group of calls came to.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Figures {
    /// Model calls.
    pub calls: u32,
    /// Prompt tokens, cached and written included.
    pub input_tokens: u64,
    /// Completion tokens.
    pub output_tokens: u64,
    /// Input tokens read from the cache.
    pub cached_tokens: u64,
    /// Input tokens written to the cache.
    pub cache_write_tokens: u64,
    /// Known USD.
    pub usd: f64,
    /// Some call had no known price, or its bill is a floor: `usd` is a
    /// lower bound.
    pub unpriced: bool,
    /// Some token count is Ryter's estimate, not the provider's: `≈`.
    pub estimated: bool,
    /// Cached over input tokens, of the calls with reported usage.
    pub cache_hit_rate: Option<f64>,
    /// Median time to first token.
    pub median_ttft_ms: Option<u64>,
    /// Output tokens a second while answering.
    pub tokens_per_second: Option<f64>,
}

/// One row of a grouping, and its sub-rows (a mode's scout, `/btw` and
/// draft calls).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Group {
    /// What the rows have in common: `build`, `anthropic`, `2026-12-18`.
    pub name: String,
    /// What they came to.
    #[serde(flatten)]
    pub figures: Figures,
    /// The rows within it, when it has any.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sub: Vec<Group>,
}

/// The last call of the conversation the provider's cache did not hold,
/// and why, as far as Ryter knows ([`CacheChange`]).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CacheMiss {
    /// What changed: `system prompt changed`, `rewind`, `unknown`...
    pub reason: String,
    /// The model it was sent to.
    pub model: String,
    /// The session's turn it was in, where the row says.
    pub turn: Option<u64>,
    /// When, unix milliseconds.
    pub ts_ms: Option<u64>,
}

/// A session's spend, every way it is grouped.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct SpendView {
    /// Every call.
    pub total: Figures,
    /// Calls with no known price, or whose bill is a floor.
    pub unpriced_calls: u32,
    /// By mode, with scout, `/btw` and draft calls as sub-rows.
    pub by_mode: Vec<Group>,
    /// By connection.
    pub by_connection: Vec<Group>,
    /// By `connection · host`, or the connection where no host is named.
    pub by_host: Vec<Group>,
    /// By model.
    pub by_model: Vec<Group>,
    /// By the tool the answer asked for.
    pub by_tool: Vec<Group>,
    /// By the MCP server `use_tool` named.
    pub by_mcp_server: Vec<Group>,
    /// By the session's turn, in order.
    pub by_turn: Vec<Group>,
    /// By UTC day, in order.
    pub by_day: Vec<Group>,
    /// By UTC month, in order.
    pub by_month: Vec<Group>,
    /// The conversation's last cache miss, if it had one.
    pub last_cache_miss: Option<CacheMiss>,
}

/// How a grouping's rows are ordered.
#[derive(Clone, Copy)]
enum Order {
    /// Most spent first, then by name: as the screens list cost.
    Spent,
    /// By name: days and months.
    Name,
    /// By number: turns, then anything that is not one.
    Number,
}

#[derive(Debug, Clone, Default)]
struct Acc {
    f: Figures,
    usage_input: u64,
    usage_cached: u64,
    ttft: Vec<u64>,
    gen_tokens: u64,
    gen_ms: u64,
}

/// The models whose calls have reported cached or written tokens. A
/// provider without cache fields reports 0 for both, and its calls' hit
/// rate is not known, as the last miss says (`no cached tokens reported`).
type Caching = std::collections::HashSet<String>;

fn caching(rows: &[SpendRecord]) -> Caching {
    rows.iter()
        .filter(|r| !r.detail.estimated && (r.cached_tokens > 0 || r.cache_write_tokens > 0))
        .map(|r| r.model.clone())
        .collect()
}

/// `v` split `n` ways, the `i`th share: the remainder goes to the first.
fn share(v: u64, i: usize, n: usize) -> u64 {
    let n = n.max(1) as u64;
    v / n + u64::from((i as u64) < v % n)
}

impl Acc {
    /// Count `r`, the `i`th of `n` groups it is split between. `caching`
    /// is the models that have reported a cache in these rows.
    fn add(&mut self, r: &SpendRecord, i: usize, n: usize, caching: &Caching) {
        let f = &mut self.f;
        f.calls += 1;
        f.input_tokens += share(r.input_tokens, i, n);
        f.output_tokens += share(r.output_tokens, i, n);
        f.cached_tokens += share(r.cached_tokens, i, n);
        f.cache_write_tokens += share(r.cache_write_tokens, i, n);
        match r.total_usd {
            Some(v) => f.usd += v / n.max(1) as f64,
            None => f.unpriced = true,
        }
        f.unpriced |= r.incomplete;
        f.estimated |= r.detail.estimated;
        // Rates and speeds are of whole calls: a split call is as fast and
        // as cached in each of its rows. The hit rate is of the models that
        // report a cache: a provider that never does is not a 0% one.
        if !r.detail.estimated && caching.contains(r.model.as_str()) {
            self.usage_input += r.input_tokens;
            self.usage_cached += r.cached_tokens;
        }
        if let Some(t) = r.detail.ttft_ms {
            self.ttft.push(t);
        }
        if let Some(ms) = generating_ms(r.detail.ttft_ms, r.detail.duration_ms)
            .filter(|_| !r.detail.estimated && r.output_tokens > 0)
        {
            self.gen_ms += ms;
            self.gen_tokens += r.output_tokens;
        }
    }

    fn figures(&self) -> Figures {
        let mut f = self.f.clone();
        f.cache_hit_rate =
            (self.usage_input > 0).then(|| self.usage_cached as f64 / self.usage_input as f64);
        f.median_ttft_ms = median_ms(&mut self.ttft.clone());
        f.tokens_per_second = tokens_per_second(self.gen_tokens, self.gen_ms);
        f
    }
}

/// The mode a row was spent in, as the screens name it.
pub fn mode_name(role: Role) -> String {
    role.to_string()
}

/// `connection · host` where a router names who served the call: the host
/// is where a bill is explained.
pub fn host_row(connection: &str, host: Option<&str>) -> String {
    match host {
        Some(h) if !h.is_empty() => format!("{connection} · {h}"),
        _ => connection.to_string(),
    }
}

/// `YYYY-MM-DD` (UTC) of a row's unix-millisecond stamp.
fn day_of(r: &SpendRecord) -> String {
    r.ts.trim().parse::<u64>().map_or_else(
        |_| NOT_RECORDED.to_string(),
        |ms| ryter_core::prompt::civil_date(ms / 86_400_000),
    )
}

/// The name of the sub-row a row goes in, if any.
type SubKey = dyn Fn(&SpendRecord) -> Option<String>;

fn grouped(
    rows: &[SpendRecord],
    caching: &Caching,
    order: Order,
    keys: impl Fn(&SpendRecord) -> Vec<String>,
    sub: Option<&SubKey>,
) -> Vec<Group> {
    let mut accs: std::collections::BTreeMap<
        String,
        (Acc, std::collections::BTreeMap<String, Acc>),
    > = std::collections::BTreeMap::new();
    for r in rows {
        let names = keys(r);
        let n = names.len();
        for (i, name) in names.into_iter().enumerate() {
            let (acc, subs) = accs.entry(name).or_default();
            acc.add(r, i, n, caching);
            if let Some(s) = sub.and_then(|f| f(r)) {
                subs.entry(s).or_default().add(r, i, n, caching);
            }
        }
    }
    let mut out: Vec<Group> = accs
        .into_iter()
        .map(|(name, (acc, subs))| Group {
            name,
            figures: acc.figures(),
            sub: {
                let mut v: Vec<Group> = subs
                    .into_iter()
                    .map(|(name, acc)| Group {
                        name,
                        figures: acc.figures(),
                        sub: Vec::new(),
                    })
                    .collect();
                sort(&mut v, Order::Spent);
                v
            },
        })
        .collect();
    sort(&mut out, order);
    out
}

fn sort(v: &mut [Group], order: Order) {
    match order {
        // Stable: equal spend stays in name order.
        Order::Spent => v.sort_by(|a, b| {
            b.figures
                .usd
                .partial_cmp(&a.figures.usd)
                .unwrap_or(std::cmp::Ordering::Equal)
        }),
        Order::Name => {}
        Order::Number => v.sort_by_key(|g| g.name.parse::<u64>().unwrap_or(u64::MAX)),
    }
}

/// The last call of the conversation itself (not a scout's, a side
/// question's or a draft's) that read nothing from the cache, and why.
fn last_miss(rows: &[SpendRecord]) -> Option<CacheMiss> {
    let conversation =
        |r: &&SpendRecord| r.kind() == CallKind::Turn && !r.detail.estimated && r.input_tokens > 0;
    let miss = rows
        .iter()
        .filter(conversation)
        .rfind(|r| r.cached_tokens == 0)?;
    let reason = match &miss.detail.cache_change {
        Some(why) => why.clone(),
        None if !rows
            .iter()
            .filter(conversation)
            .any(|r| r.model == miss.model && r.cached_tokens > 0) =>
        {
            CacheChange::NONE_REPORTED.to_string()
        }
        None => CacheChange::UNKNOWN.to_string(),
    };
    Some(CacheMiss {
        reason,
        model: miss.model.clone(),
        turn: miss.detail.turn,
        ts_ms: miss.ts.trim().parse().ok(),
    })
}

impl SpendView {
    /// Every grouping of `rows`, a session's spend log, oldest first.
    pub fn of(rows: &[SpendRecord]) -> Self {
        let caching = caching(rows);
        let mut total = Acc::default();
        for r in rows {
            total.add(r, 0, 1, &caching);
        }
        let kind_sub = |r: &SpendRecord| -> Option<String> {
            Some(r.kind())
                .filter(|k| *k != CallKind::Turn)
                .map(|k| k.label().to_string())
        };
        let recorded = |r: &SpendRecord| r.detail.call.is_some();
        Self {
            total: total.figures(),
            unpriced_calls: rows
                .iter()
                .filter(|r| r.total_usd.is_none() || r.incomplete)
                .count() as u32,
            by_mode: grouped(
                rows,
                &caching,
                Order::Spent,
                |r| vec![mode_name(r.role)],
                Some(&kind_sub),
            ),
            by_connection: grouped(
                rows,
                &caching,
                Order::Spent,
                |r| vec![r.connection.clone()],
                None,
            ),
            by_host: grouped(
                rows,
                &caching,
                Order::Spent,
                |r| vec![host_row(&r.connection, r.host.as_deref())],
                None,
            ),
            by_model: grouped(
                rows,
                &caching,
                Order::Spent,
                |r| vec![r.model.clone()],
                None,
            ),
            by_tool: grouped(
                rows,
                &caching,
                Order::Spent,
                |r| {
                    if !recorded(r) {
                        vec![NOT_RECORDED.to_string()]
                    } else if r.detail.tools.is_empty() {
                        vec![NO_TOOL.to_string()]
                    } else {
                        r.detail.tools.clone()
                    }
                },
                None,
            ),
            by_mcp_server: grouped(rows, &caching, Order::Spent, |r| r.detail.mcp.clone(), None),
            by_turn: grouped(
                rows,
                &caching,
                Order::Number,
                |r| {
                    vec![
                        r.detail
                            .turn
                            .map_or_else(|| NOT_RECORDED.to_string(), |t| t.to_string()),
                    ]
                },
                None,
            ),
            by_day: grouped(rows, &caching, Order::Name, |r| vec![day_of(r)], None),
            by_month: grouped(
                rows,
                &caching,
                Order::Name,
                |r| {
                    let d = day_of(r);
                    vec![if d == NOT_RECORDED {
                        d
                    } else {
                        d[..7].to_string()
                    }]
                },
                None,
            ),
            last_cache_miss: last_miss(rows),
        }
    }

    /// Each grouping by the name the CSV's `group` column gives it.
    pub fn groupings(&self) -> [(&'static str, &[Group]); 9] {
        [
            ("mode", &self.by_mode),
            ("connection", &self.by_connection),
            ("host", &self.by_host),
            ("model", &self.by_model),
            ("tool", &self.by_tool),
            ("mcp_server", &self.by_mcp_server),
            ("turn", &self.by_turn),
            ("day", &self.by_day),
            ("month", &self.by_month),
        ]
    }

    /// The view as CSV: a `total` line, then each grouping's rows. A
    /// sub-row names the row it is under in `under`. Rates are fractions,
    /// empty where not known.
    pub fn csv(&self) -> String {
        let mut s = String::from(CSV_HEADER);
        s.push('\n');
        csv_line(&mut s, "total", "", &self.total, "");
        for (group, rows) in self.groupings() {
            for g in rows {
                csv_line(&mut s, group, &g.name, &g.figures, "");
                for sub in &g.sub {
                    csv_line(&mut s, group, &sub.name, &sub.figures, &g.name);
                }
            }
        }
        s
    }
}

/// The CSV's columns. The first nine are those the export had before
/// 0.75.0.
pub const CSV_HEADER: &str = "group,name,calls,input_tokens,output_tokens,cached_tokens,\
cache_write_tokens,usd,unpriced,estimated,cache_hit_rate,median_ttft_ms,tokens_per_second,under";

/// A CSV field: quoted when it holds a comma, a quote or a line break.
fn field(v: &str) -> String {
    if v.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", v.replace('"', "\"\""))
    } else {
        v.to_string()
    }
}

fn csv_line(s: &mut String, group: &str, name: &str, f: &Figures, under: &str) {
    let opt = |v: Option<f64>, places: usize| v.map_or(String::new(), |v| format!("{v:.places$}"));
    s.push_str(&format!(
        "{},{},{},{},{},{},{},{:.6},{},{},{},{},{},{}\n",
        field(group),
        field(name),
        f.calls,
        f.input_tokens,
        f.output_tokens,
        f.cached_tokens,
        f.cache_write_tokens,
        f.usd,
        f.unpriced,
        f.estimated,
        opt(f.cache_hit_rate, 4),
        f.median_ttft_ms.map_or(String::new(), |v| v.to_string()),
        opt(f.tokens_per_second, 1),
        field(under),
    ));
}

/// The row a spend event was written as, stamped `ts` (unix millis as a
/// string): a screen adding calls as they come keeps these.
pub fn record_of(event: &AgentEvent, ts: String) -> Option<SpendRecord> {
    let AgentEvent::Spend {
        connection,
        model,
        role,
        input_tokens,
        output_tokens,
        cached_tokens,
        cache_write_tokens,
        total_usd,
        incomplete,
        scout,
        host,
        detail,
    } = event
    else {
        return None;
    };
    Some(SpendRecord {
        schema: ryter_core::schema::WRITES,
        ts,
        connection: connection.clone(),
        model: model.clone(),
        role: *role,
        input_tokens: *input_tokens,
        output_tokens: *output_tokens,
        cached_tokens: *cached_tokens,
        cache_write_tokens: *cache_write_tokens,
        total_usd: *total_usd,
        incomplete: *incomplete,
        scout: *scout,
        host: host.clone(),
        forked: false,
        detail: detail.clone(),
    })
}

/// Unix milliseconds now, as a spend row's `ts`.
pub fn now_ts() -> String {
    ryter_core::event::now_ms().to_string()
}

/// `≈` before a figure that is Ryter's estimate, nothing otherwise.
pub fn approx(estimated: bool) -> &'static str {
    if estimated { "≈" } else { "" }
}

/// `83%`, or `—` with nothing to measure.
pub fn hit_rate_label(rate: Option<f64>) -> String {
    rate.map_or_else(|| "—".into(), |r| format!("{:.0}%", r * 100.0))
}

/// `1.2 s` / `850 ms`, or `—`.
pub fn ttft_label(ms: Option<u64>) -> String {
    match ms {
        None => "—".into(),
        Some(ms) if ms >= 1000 => format!("{:.1} s", ms as f64 / 1000.0),
        Some(ms) => format!("{ms} ms"),
    }
}

/// `42 tok/s`, or `—`.
pub fn speed_label(tps: Option<f64>) -> String {
    tps.map_or_else(|| "—".into(), |t| format!("{t:.0} tok/s"))
}

/// The line that says the last cache miss: `last cache miss: rewind
/// (turn 4, claude-opus-5)`.
pub fn last_miss_line(miss: &CacheMiss) -> String {
    match miss.turn {
        Some(t) => format!(
            "last cache miss: {} (turn {t}, {})",
            miss.reason, miss.model
        ),
        None => format!("last cache miss: {} ({})", miss.reason, miss.model),
    }
}

/// The groupings as both screens title them, in the order they offer
/// them: the key is [`SpendView::groupings`]'s (the CSV's `group`).
pub const GROUPING_TITLES: [(&str, &str); 9] = [
    ("mode", "by mode"),
    ("connection", "by connection"),
    ("host", "by host"),
    ("model", "by model"),
    ("tool", "by tool"),
    ("mcp_server", "by MCP server"),
    ("turn", "by turn"),
    ("day", "by day"),
    ("month", "by month"),
];

/// The review's columns, after the row's name: what [`cells`] gives.
pub const COLUMNS: [&str; 9] = [
    "calls", "input", "output", "cached", "written", "usd", "hit", "ttft", "speed",
];

/// What a row with an estimated count says it is, under the table.
pub const ESTIMATE_NOTE: &str =
    "≈ Ryter's own count (bytes / 4): the provider reported no usage for some call";

/// What a grouping with no rows says.
pub const NOTHING_YET: &str = "nothing spent yet";

/// What a group cost: `$0.004`, `$1.20+` when some call had no price or its
/// bill is a floor, `$?.??` when none had one. Never a fake `$0.00`.
pub fn usd_cell(f: &Figures) -> String {
    if f.unpriced && f.usd == 0.0 {
        "$?.??".into()
    } else if f.unpriced {
        format!("{}+", ryter_core::format_usd_fine(f.usd))
    } else {
        ryter_core::format_usd_fine(f.usd)
    }
}

/// A token count as the screens print it: `≈1.2k` where it is an estimate.
pub fn tokens_cell(n: u64, estimated: bool) -> String {
    format!("{}{}", approx(estimated), ryter_core::format_tokens(n))
}

/// A row's cells under [`COLUMNS`].
pub fn cells(f: &Figures) -> [String; 9] {
    [
        f.calls.to_string(),
        tokens_cell(f.input_tokens, f.estimated),
        tokens_cell(f.output_tokens, f.estimated),
        tokens_cell(f.cached_tokens, f.estimated),
        tokens_cell(f.cache_write_tokens, f.estimated),
        usd_cell(f),
        hit_rate_label(f.cache_hit_rate),
        ttft_label(f.median_ttft_ms),
        speed_label(f.tokens_per_second),
    ]
}

/// `cache hit 83% · median TTFT 850 ms · 42 tok/s`: a group's speed and
/// cache in one line, as `ryter spend` and both screens say it.
pub fn figures_line(f: &Figures) -> String {
    format!(
        "cache hit {} · median TTFT {} · {}",
        hit_rate_label(f.cache_hit_rate),
        ttft_label(f.median_ttft_ms),
        speed_label(f.tokens_per_second),
    )
}

/// What a grouping is called on screen, by its CSV name
/// ([`SpendView::groupings`]): `mcp_server` is `MCP server`.
pub fn grouping_label(group: &str) -> &str {
    match group {
        "mcp_server" => "MCP server",
        other => other,
    }
}

/// What a grouping with no rows says: only calls that named an MCP server
/// are under it, so an empty one says that.
pub fn grouping_empty(group: &str) -> &'static str {
    match group {
        "mcp_server" => "no call named an MCP server",
        _ => "nothing spent yet",
    }
}

/// Where a screen's CSV of the spend review goes: `<home>/exports/`, beside
/// the session exports (0.73.0), named for the session and the time.
pub fn csv_path(home: &std::path::Path, session_id: &str) -> std::path::PathBuf {
    let id: String = session_id.chars().take(8).collect();
    let id = if id.is_empty() { "session".into() } else { id };
    home.join("exports")
        .join(format!("spend-{id}-{}.csv", ryter_core::event::now_ms()))
}

/// `unpriced: 2 of 9 calls had no known rate, so the total is at least
/// this`, or nothing with every call priced. A fact about the total, not
/// a warning.
pub fn unpriced_line(view: &SpendView) -> Option<String> {
    (view.unpriced_calls > 0).then(|| {
        format!(
            "unpriced: {} of {} calls had no known rate, so the total is at least this",
            view.unpriced_calls, view.total.calls
        )
    })
}

/// Write `view`'s CSV to [`csv_path`], making the folder, readable by the
/// user alone as the session exports are. Returns where it went.
pub fn write_csv(
    home: &std::path::Path,
    session_id: &str,
    view: &SpendView,
) -> Result<std::path::PathBuf, String> {
    let short: String = session_id.chars().take(8).collect();
    let short = if short.is_empty() {
        "session".to_string()
    } else {
        short
    };
    let dir = home.join("exports");
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder
        .create(&dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?;
    let path = dir.join(format!("spend-{short}-{}.csv", ryter_core::event::now_ms()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut f = options
        .open(&path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    // The mode above holds only for a file made here.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        f.set_permissions(std::fs::Permissions::from_mode(0o600))
            .map_err(|e| format!("{}: {e}", path.display()))?;
    }
    use std::io::Write;
    f.write_all(view.csv().as_bytes())
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(path)
}

/// What both screens say once the CSV is written.
pub fn exported_line(path: &std::path::Path) -> String {
    format!("spend exported to {}", path.display())
}

/// [`write_csv`] under the name the window calls it by.
pub fn export_csv(
    home: &std::path::Path,
    session_id: &str,
    view: &SpendView,
) -> Result<std::path::PathBuf, String> {
    write_csv(home, session_id, view)
}

#[cfg(test)]
mod tests;
