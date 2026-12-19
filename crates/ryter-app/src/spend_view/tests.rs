use super::*;
use ryter_core::session::CallDetail;

/// 2026-12-17 12:00 UTC and the next day, in unix millis.
const DEC_17: u64 = 1_797_508_800_000;
const DAY: u64 = 86_400_000;

#[allow(clippy::too_many_arguments)]
fn row(
    ts: u64,
    role: Role,
    connection: &str,
    host: Option<&str>,
    model: &str,
    (input, cached, output): (u64, u64, u64),
    usd: Option<f64>,
    detail: CallDetail,
) -> SpendRecord {
    SpendRecord {
        schema: 1,
        ts: ts.to_string(),
        connection: connection.into(),
        model: model.into(),
        role,
        input_tokens: input,
        output_tokens: output,
        cached_tokens: cached,
        cache_write_tokens: 0,
        total_usd: usd,
        incomplete: false,
        scout: matches!(detail.call, Some(CallKind::Scout | CallKind::Btw)),
        host: host.map(str::to_string),
        forked: false,
        detail,
    }
}

fn turn(n: u64, tools: &[&str], change: Option<&str>) -> CallDetail {
    CallDetail {
        call: Some(CallKind::Turn),
        ttft_ms: Some(400 + n * 100),
        duration_ms: Some(2_400 + n * 100),
        turn: Some(n),
        tools: tools.iter().map(|t| (*t).to_string()).collect(),
        mcp: Vec::new(),
        cache_change: change.map(str::to_string),
        estimated: false,
    }
}

/// A session: two plan calls on OpenRouter (one served by a named host),
/// a scout under plan, three build calls on Anthropic (one asking for two
/// tools, one through MCP), a /btw under build, and a call the next day.
fn fixture() -> Vec<SpendRecord> {
    let scout = CallDetail {
        call: Some(CallKind::Scout),
        ttft_ms: Some(200),
        duration_ms: Some(1_200),
        turn: Some(1),
        tools: vec!["read_file".into()],
        ..CallDetail::default()
    };
    let btw = CallDetail {
        call: Some(CallKind::Btw),
        turn: Some(2),
        ..CallDetail::default()
    };
    let mut mcp = turn(3, &["use_tool"], None);
    mcp.mcp = vec!["github".into()];
    vec![
        row(
            DEC_17,
            Role::Plan,
            "openrouter",
            Some("DeepInfra"),
            "glm",
            (1_000, 0, 100),
            Some(0.10),
            turn(1, &["grep"], Some(CacheChange::FIRST_CALL)),
        ),
        row(
            DEC_17 + 1,
            Role::Plan,
            "openrouter",
            None,
            "glm",
            (1_200, 900, 100),
            Some(0.05),
            turn(1, &[], None),
        ),
        row(
            DEC_17 + 2,
            Role::Plan,
            "openrouter",
            None,
            "flash",
            (500, 0, 50),
            Some(0.01),
            scout,
        ),
        row(
            DEC_17 + 3,
            Role::Build,
            "anthropic",
            None,
            "opus",
            (2_000, 0, 300),
            Some(0.40),
            turn(2, &["write", "bash"], Some(CacheChange::MODEL_CHANGED)),
        ),
        row(
            DEC_17 + 4,
            Role::Build,
            "anthropic",
            None,
            "opus",
            (2_100, 2_000, 30),
            Some(0.02),
            btw,
        ),
        row(
            DEC_17 + 5,
            Role::Build,
            "anthropic",
            None,
            "opus",
            (2_400, 2_000, 200),
            Some(0.08),
            mcp,
        ),
        row(
            DEC_17 + DAY,
            Role::Build,
            "anthropic",
            None,
            "opus",
            (3_000, 0, 101),
            None,
            turn(4, &[], Some(CacheChange::REWIND)),
        ),
    ]
}

fn names(groups: &[Group]) -> Vec<&str> {
    groups.iter().map(|g| g.name.as_str()).collect()
}

fn find<'a>(groups: &'a [Group], name: &str) -> &'a Group {
    groups
        .iter()
        .find(|g| g.name == name)
        .unwrap_or_else(|| panic!("no {name} in {:?}", names(groups)))
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

#[test]
fn every_grouping_from_the_same_rows() {
    let v = SpendView::of(&fixture());
    assert_eq!(v.total.calls, 7);
    assert!(close(v.total.usd, 0.66), "{}", v.total.usd);
    assert!(v.total.unpriced, "the last call had no price");
    assert_eq!(v.unpriced_calls, 1);

    // Mode: most spent first; scout and /btw are sub-rows of the asking
    // mode and counted in it.
    assert_eq!(names(&v.by_mode), ["build", "plan"]);
    let plan = find(&v.by_mode, "plan");
    assert_eq!(plan.figures.calls, 3);
    assert!(close(plan.figures.usd, 0.16));
    assert_eq!(names(&plan.sub), ["scout"]);
    assert_eq!(plan.sub[0].figures.calls, 1);
    let build = find(&v.by_mode, "build");
    assert_eq!(names(&build.sub), ["/btw"]);

    assert_eq!(names(&v.by_connection), ["anthropic", "openrouter"]);
    assert_eq!(find(&v.by_connection, "openrouter").figures.calls, 3);
    // Host: the connection, or `connection · host` where one is named.
    assert_eq!(find(&v.by_host, "openrouter · DeepInfra").figures.calls, 1);
    assert_eq!(find(&v.by_host, "openrouter").figures.calls, 2);
    assert_eq!(names(&v.by_model), ["opus", "glm", "flash"]);

    // Tools: a call asking for two is one call in each, its cost split.
    let write = find(&v.by_tool, "write");
    let bash = find(&v.by_tool, "bash");
    assert_eq!((write.figures.calls, bash.figures.calls), (1, 1));
    assert!(close(write.figures.usd, 0.20) && close(bash.figures.usd, 0.20));
    assert_eq!(
        write.figures.output_tokens + bash.figures.output_tokens,
        300
    );
    assert_eq!(find(&v.by_tool, NO_TOOL).figures.calls, 3);
    let tool_usd: f64 = v.by_tool.iter().map(|g| g.figures.usd).sum();
    assert!(
        close(tool_usd, v.total.usd),
        "tool rows add up to the total"
    );
    let tool_in: u64 = v.by_tool.iter().map(|g| g.figures.input_tokens).sum();
    assert_eq!(tool_in, v.total.input_tokens);

    assert_eq!(names(&v.by_mcp_server), ["github"]);
    assert_eq!(v.by_mcp_server[0].figures.calls, 1);

    // Turns in number order, days and months in date order (UTC).
    assert_eq!(names(&v.by_turn), ["1", "2", "3", "4"]);
    assert_eq!(find(&v.by_turn, "1").figures.calls, 3);
    assert_eq!(names(&v.by_day), ["2026-12-17", "2026-12-18"]);
    assert_eq!(find(&v.by_day, "2026-12-18").figures.calls, 1);
    assert_eq!(names(&v.by_month), ["2026-12"]);
    assert_eq!(v.by_month[0].figures.calls, 7);
}

#[test]
fn hit_rate_speed_and_the_last_miss() {
    let v = SpendView::of(&fixture());
    // Cached over input, of calls with reported usage.
    let glm = find(&v.by_model, "glm");
    assert!(close(glm.figures.cache_hit_rate.unwrap(), 900.0 / 2_200.0));
    // flash never reported a cache: its rate is not known, not 0%, and
    // its input is not in the total's.
    assert_eq!(find(&v.by_model, "flash").figures.cache_hit_rate, None);
    let total = v.total.cache_hit_rate.unwrap();
    assert!(close(total, 4_900.0 / 11_700.0), "{total}");
    // Median TTFT of glm's two calls: 500 and 500.
    assert_eq!(glm.figures.median_ttft_ms, Some(500));
    // Output over the time from first token to end: 200 tokens in 4 s.
    let tps = glm.figures.tokens_per_second.unwrap();
    assert!(close(tps, 200.0 / 4.0), "{tps}");
    // A call with no timing has no speed of its own.
    let btw = &find(&v.by_mode, "build").sub[0];
    assert_eq!(
        (btw.figures.median_ttft_ms, btw.figures.tokens_per_second),
        (None, None)
    );

    // The last miss of the conversation is turn 4's, after a rewind; the
    // scout's uncached call is not the conversation's.
    let miss = v.last_cache_miss.clone().unwrap();
    assert_eq!(miss.reason, "rewind");
    assert_eq!((miss.turn, miss.model.as_str()), (Some(4), "opus"));
    assert_eq!(miss.ts_ms, Some(DEC_17 + DAY));
    assert_eq!(
        last_miss_line(&miss),
        "last cache miss: rewind (turn 4, opus)"
    );

    // Nothing written: unknown, or that the model never reported a hit.
    let mut rows = fixture();
    rows.last_mut().unwrap().detail.cache_change = None;
    assert_eq!(
        SpendView::of(&rows).last_cache_miss.unwrap().reason,
        "unknown"
    );
    let only = vec![row(
        DEC_17,
        Role::Build,
        "local",
        None,
        "llama",
        (800, 0, 10),
        Some(0.0),
        turn(1, &[], None),
    )];
    assert_eq!(
        SpendView::of(&only).last_cache_miss.unwrap().reason,
        CacheChange::NONE_REPORTED
    );
    // 0.75.0 review: and its hit rate is "—", not a measured 0%.
    let none = SpendView::of(&only);
    assert_eq!(none.total.cache_hit_rate, None);
    assert_eq!(hit_rate_label(none.total.cache_hit_rate), "—");
    // A model that wrote to its cache reports one, so a miss is a 0%.
    let mut wrote = only.clone();
    wrote[0].cache_write_tokens = 800;
    assert_eq!(SpendView::of(&wrote).total.cache_hit_rate, Some(0.0));
    // Every call cached: no miss.
    let mut hits = fixture();
    hits.retain(|r| r.cached_tokens > 0 && r.kind() == CallKind::Turn);
    assert!(SpendView::of(&hits).last_cache_miss.is_none());
}

#[test]
fn estimates_are_flagged_and_left_out_of_rates() {
    let mut rows = fixture();
    let mut est = turn(5, &[], None);
    est.estimated = true;
    rows.push(row(
        DEC_17 + DAY + 1,
        Role::Build,
        "anthropic",
        None,
        "opus",
        (9_000, 0, 900),
        None,
        est,
    ));
    let v = SpendView::of(&rows);
    assert!(v.total.estimated);
    assert!(find(&v.by_turn, "5").figures.estimated);
    assert!(!find(&v.by_turn, "4").figures.estimated);
    assert!(!find(&v.by_model, "glm").figures.estimated);
    // The estimate's input is not a miss, nor in the hit rate.
    assert!(close(v.total.cache_hit_rate.unwrap(), 4_900.0 / 11_700.0));
    assert_eq!(v.last_cache_miss.unwrap().turn, Some(4));
    assert_eq!(approx(true), "≈");
    assert_eq!(approx(false), "");
}

/// A row written before 0.75.0 reads, and is counted where it can be:
/// a scout's by its mark, and `not recorded` where it says nothing.
#[test]
fn old_rows_without_the_new_fields_read() {
    let old = r#"{"schema":1,"ts":"1797508800000","connection":"c","model":"m","role":"plan","input_tokens":10,"output_tokens":2,"cached_tokens":0,"total_usd":0.5,"incomplete":false}
{"schema":1,"ts":"1797508800001","connection":"c","model":"m","role":"plan","input_tokens":10,"output_tokens":2,"cached_tokens":5,"total_usd":0.25,"incomplete":false,"scout":true}
{"ts":"x","connection":"c","model":"m","role":"build","input_tokens":1,"output_tokens":1,"cached_tokens":0}"#;
    let rows: Vec<SpendRecord> = old
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(rows[0].detail, CallDetail::default());
    assert_eq!(rows[1].kind(), CallKind::Scout);
    let v = SpendView::of(&rows);
    assert_eq!(v.total.calls, 3);
    assert_eq!(names(&find(&v.by_mode, "plan").sub), ["scout"]);
    assert_eq!(names(&v.by_tool), [NOT_RECORDED]);
    assert_eq!(names(&v.by_turn), [NOT_RECORDED]);
    assert!(v.by_mcp_server.is_empty());
    assert_eq!(names(&v.by_day), ["2026-12-17", NOT_RECORDED]);
    assert_eq!(v.total.median_ttft_ms, None);
    // The old rows' miss has no reason written, and their model never
    // reported a hit in the conversation (the scout's is its own).
    assert_eq!(
        v.last_cache_miss.unwrap().reason,
        CacheChange::NONE_REPORTED
    );
    // Written again, an old row gains nothing it did not have.
    let again = serde_json::to_value(&rows[0]).unwrap();
    assert!(again.get("ttft_ms").is_none() && again.get("call").is_none());
}

#[test]
fn the_csv_has_every_grouping_and_its_sub_rows() {
    let v = SpendView::of(&fixture());
    let csv = v.csv();
    let lines: Vec<&str> = csv.lines().collect();
    assert_eq!(lines[0], CSV_HEADER);
    assert!(
        lines[0].starts_with(
            "group,name,calls,input_tokens,output_tokens,cached_tokens,cache_write_tokens,usd,unpriced,"
        ),
        "the columns it had come first"
    );
    assert!(lines[1].starts_with("total,,7,"), "{}", lines[1]);
    for group in [
        "mode",
        "connection",
        "host",
        "model",
        "tool",
        "mcp_server",
        "turn",
        "day",
        "month",
    ] {
        assert!(
            lines.iter().any(|l| l.starts_with(&format!("{group},"))),
            "{group} missing:\n{csv}"
        );
    }
    let scout = lines.iter().find(|l| l.starts_with("mode,scout,")).unwrap();
    assert!(scout.ends_with(",plan"), "{scout}");
    let glm = lines.iter().find(|l| l.starts_with("model,glm,")).unwrap();
    assert_eq!(
        *glm,
        "model,glm,2,2200,200,900,0,0.150000,false,false,0.4091,500,50.0,"
    );
    // Every line has every column.
    let n = CSV_HEADER.split(',').count();
    assert!(lines.iter().all(|l| l.split(',').count() == n), "{csv}");
    // A name with a comma is quoted.
    let mut rows = fixture();
    rows[0].model = "a,b".into();
    assert!(SpendView::of(&rows).csv().contains("model,\"a,b\","));
}

#[test]
fn a_spend_event_is_the_row_it_was_written_as() {
    let rows = fixture();
    let r = &rows[3];
    let event = AgentEvent::Spend {
        connection: r.connection.clone(),
        model: r.model.clone(),
        role: r.role,
        input_tokens: r.input_tokens,
        output_tokens: r.output_tokens,
        cached_tokens: r.cached_tokens,
        cache_write_tokens: r.cache_write_tokens,
        total_usd: r.total_usd,
        incomplete: r.incomplete,
        scout: r.scout,
        host: r.host.clone(),
        detail: r.detail.clone(),
    };
    let back = record_of(&event, r.ts.clone()).unwrap();
    assert_eq!(
        serde_json::to_value(&back).unwrap(),
        serde_json::to_value(r).unwrap()
    );
    // The event says the same on the wire: its fields are flat.
    let wire = serde_json::to_value(&event).unwrap();
    assert_eq!(wire["kind"], "spend");
    assert_eq!(wire["call"], "turn");
    assert_eq!(wire["ttft_ms"], 600);
    assert_eq!(wire["tools"], serde_json::json!(["write", "bash"]));
    let read: AgentEvent = serde_json::from_value(wire).unwrap();
    assert_eq!(read, event);
    assert!(record_of(&AgentEvent::Cancelled, String::new()).is_none());
}

#[test]
fn labels() {
    assert_eq!(hit_rate_label(Some(0.834)), "83%");
    assert_eq!(hit_rate_label(None), "—");
    assert_eq!(ttft_label(Some(850)), "850 ms");
    assert_eq!(ttft_label(Some(1_250)), "1.2 s");
    assert_eq!(speed_label(Some(41.6)), "42 tok/s");
    assert_eq!(host_row("openrouter", Some("x")), "openrouter · x");
    assert_eq!(host_row("openrouter", Some("")), "openrouter");
}

/// The line every screen puts under the total, and the grouping names.
#[test]
fn the_figures_line_and_groupings_say_the_same_everywhere() {
    let f = Figures {
        cache_hit_rate: Some(0.5),
        median_ttft_ms: Some(1_500),
        tokens_per_second: Some(40.0),
        ..Figures::default()
    };
    assert_eq!(
        figures_line(&f),
        "cache hit 50% · median TTFT 1.5 s · 40 tok/s"
    );
    assert_eq!(
        figures_line(&Figures::default()),
        "cache hit — · median TTFT — · —"
    );
    assert_eq!(grouping_label("mcp_server"), "MCP server");
    assert_eq!(grouping_label("day"), "day");
    assert_eq!(grouping_empty("mcp_server"), "no call named an MCP server");
    assert_eq!(grouping_empty("tool"), "nothing spent yet");
}

#[test]
fn cells_say_cost_tokens_speed_and_hit_rate() {
    let f = Figures {
        calls: 3,
        input_tokens: 12_000,
        output_tokens: 900,
        cached_tokens: 10_000,
        cache_write_tokens: 0,
        usd: 0.042,
        cache_hit_rate: Some(0.833),
        median_ttft_ms: Some(850),
        tokens_per_second: Some(41.6),
        ..Figures::default()
    };
    assert_eq!(
        cells(&f),
        [
            "3", "12k", "900", "10k", "0", "$0.042", "83%", "850 ms", "42 tok/s"
        ]
        .map(String::from)
    );
    assert_eq!(cells(&f).len(), COLUMNS.len());
    assert_eq!(
        figures_line(&f),
        "cache hit 83% · median TTFT 850 ms · 42 tok/s"
    );
    // An estimate is marked on every count; a price is never a fake $0.
    let est = Figures {
        estimated: true,
        unpriced: true,
        input_tokens: 1_200,
        ..Figures::default()
    };
    let c = cells(&est);
    assert_eq!((c[1].as_str(), c[2].as_str()), ("≈1.2k", "≈0"));
    assert_eq!(c[5], "$?.??");
    assert_eq!(
        (c[6].as_str(), c[7].as_str(), c[8].as_str()),
        ("—", "—", "—")
    );
    let floor = Figures {
        unpriced: true,
        usd: 1.2,
        ..Figures::default()
    };
    assert_eq!(usd_cell(&floor), "$1.20+");
}

#[test]
fn every_grouping_has_a_title_in_order() {
    let view = SpendView::of(&fixture());
    let keys: Vec<&str> = view.groupings().iter().map(|(k, _)| *k).collect();
    let titled: Vec<&str> = GROUPING_TITLES.iter().map(|(k, _)| *k).collect();
    assert_eq!(keys, titled);
}

#[test]
fn unpriced_is_said_only_when_some_call_was() {
    let mut rows: Vec<SpendRecord> = fixture()
        .into_iter()
        .filter(|r| r.total_usd.is_some() && !r.incomplete)
        .collect();
    let view = SpendView::of(&rows);
    assert_eq!(view.unpriced_calls, 0);
    assert_eq!(unpriced_line(&view), None);
    rows[0].total_usd = None;
    let view = SpendView::of(&rows);
    assert_eq!(
        unpriced_line(&view).unwrap(),
        format!(
            "unpriced: 1 of {} calls had no known rate, so the total is at least this",
            rows.len()
        )
    );
}

#[test]
fn the_csv_export_goes_to_exports_readable_by_you_alone() {
    let home = tempfile::tempdir().unwrap();
    let view = SpendView::of(&fixture());
    let path = export_csv(home.path(), "0123456789abcdef", &view).unwrap();
    assert_eq!(path.parent().unwrap(), home.path().join("exports"));
    let name = path.file_name().unwrap().to_string_lossy().into_owned();
    assert!(
        name.starts_with("spend-01234567-") && name.ends_with(".csv"),
        "{name}"
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), view.csv());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0, "{mode:o}");
        let dir = std::fs::metadata(home.path().join("exports")).unwrap();
        assert_eq!(dir.permissions().mode() & 0o077, 0);
    }
    // No session id yet: still a name.
    let path = export_csv(home.path(), "", &view).unwrap();
    assert!(
        path.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("spend-session-")
    );
}

/// A keep-warm ping (0.77.0) is its own kind: a sub-row of the mode it
/// kept warm, counted in it and in the total, and never the last miss.
#[test]
fn keep_warm_pings_are_a_sub_row_of_their_own() {
    let warm = CallDetail {
        call: Some(CallKind::CacheWarm),
        duration_ms: Some(300),
        turn: Some(1),
        ..CallDetail::default()
    };
    let rows = vec![
        row(
            DEC_17,
            Role::Build,
            "anthropic",
            None,
            "opus",
            (10_000, 0, 50),
            Some(0.10),
            turn(1, &[], Some(CacheChange::FIRST_CALL)),
        ),
        row(
            DEC_17 + 270_000,
            Role::Build,
            "anthropic",
            None,
            "opus",
            (10_000, 10_000, 0),
            Some(0.01),
            warm.clone(),
        ),
        row(
            DEC_17 + 540_000,
            Role::Build,
            "anthropic",
            None,
            "opus",
            (10_000, 10_000, 0),
            Some(0.01),
            warm,
        ),
    ];
    let v = SpendView::of(&rows);
    assert_eq!(v.total.calls, 3);
    assert!(close(v.total.usd, 0.12));
    let build = find(&v.by_mode, "build");
    assert_eq!(names(&build.sub), ["cache warm"]);
    assert_eq!(build.sub[0].figures.calls, 2);
    assert!(close(build.sub[0].figures.usd, 0.02));
    // The conversation's own first call is still the last miss.
    assert_eq!(
        v.last_cache_miss.as_ref().unwrap().reason,
        CacheChange::FIRST_CALL
    );
}
